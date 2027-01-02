//! Starts the units of a workspace through phase, reports long waits, handles
//! start problems and units withheld for missing secrets, and rolls back apps
//! started from nothing on failure or cancellation.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use phase::{
    AppName, AppOutcome, AppReport, Note, Phase, Report, Selection, StartProblem, StartedBy,
    StatusRow, Target, UpDeadlines, WaitNotice, WorkspaceId,
};

use super::build::{ReadSecrets, Reading, Starting};
use super::down::{blocked, selection, startable};
use super::status::{ended, pid};
use super::{BUILD_WAIT, BuildsPassed, errored, left};
use crate::clock;
use crate::error::Error;
use crate::manifest::{Manifest, ReadyCheck};
use crate::name::WorkspaceName;
use crate::phase_plan::{self, MAIN, secrets::WithSecrets};
use crate::printable::printable;
use crate::record::Workspace;
use crate::runs::outcome::QUOTED_LINES;
use crate::runs::{Beside, FailedStart, ProcessNote, ProcessStatus, Runs, UpOutcome, Waited};
use crate::service::{POSTGRES_APP, PROVISION_APP};
use crate::store::Store;

/// How long `up` gives phase beyond the selected units' readiness
/// timeouts, which covers pulling an image and starting each keeper.
const START_MARGIN: Duration = Duration::from_secs(600);

/// What [`Runs::with_wait_notice`] names: how long a wait takes before the
/// call, and what to call with the unit, what `up` waits for, and how long it
/// waits in all.
pub(in crate::runs) type LongWaits = (Duration, fn(&str, &Waited, Duration));

/// A unit that failed to start, as phase reports it.
struct Failed<'a> {
    /// The unit.
    unit: &'a str,
    /// Why it failed.
    problem: &'a StartProblem,
    /// Which operation had started it.
    started_by: StartedBy,
    /// Its log file, or `None` for a container.
    log: Option<PathBuf>,
    /// The running units that depend on it, or none when phase stopped it.
    needed_by: Vec<String>,
}

/// Returns the notes of `report` that mxv shows, by unit: the host
/// processes that `up` restarted because their part of the plan or a value
/// they use changed.
pub(super) fn notes_of(report: &Report) -> BTreeMap<String, Vec<ProcessNote>> {
    let mut notes: BTreeMap<String, Vec<ProcessNote>> = BTreeMap::new();
    for app in &report.apps {
        for note in &app.notes {
            let shown = match note {
                Note::PlanChanged { message, .. } => ProcessNote::PlanChanged {
                    message: message.clone(),
                },
                Note::ListenerUnknown { .. }
                | Note::DetachedListener { .. }
                | Note::NotOurs { .. }
                | Note::GroupUnverified { .. }
                | Note::Unstoppable { .. } => continue,
                _ => continue,
            };
            notes
                .entry(app.app.as_str().to_owned())
                .or_default()
                .push(shown);
        }
    }
    notes
}

/// Returns the apps of `report` that a failed `up` rolls back.
pub(super) fn started_from_nothing(report: &Report) -> Vec<Target> {
    report
        .apps
        .iter()
        .filter(|app| matches!(app.outcome, AppOutcome::Started))
        .map(|app| Target {
            app: app.app.clone(),
            process: None,
        })
        .collect()
}

/// Returns a warning for each app of `started`, of the workspace
/// `workspace`, that `down` did not stop: every one when `down` holds the
/// reason that phase could not stop them, and otherwise each one whose
/// outcome says that it may still run. `dependants` gives the running units
/// that depend on a unit, which the `mxv down` of the warning names too,
/// because it keeps a unit that a running one needs.
pub(super) fn unstopped(
    workspace: &WorkspaceName,
    started: &[Target],
    down: Result<Report, String>,
    dependants: impl Fn(&str) -> Vec<String>,
) -> Vec<ProcessNote> {
    started
        .iter()
        .filter_map(|target| {
            let reason = match &down {
                Err(reason) => reason.clone(),
                Ok(report) => left_running(report, target)?,
            };
            let unit = target.app.as_str();
            let by = dependants(unit);
            let (named, stops) = if by.is_empty() {
                (unit.to_owned(), "stops it".to_owned())
            } else {
                (
                    format!("{} {unit}", by.join(" ")),
                    format!(
                        "stops it and the running units that depend on it: {}",
                        by.join(", ")
                    ),
                )
            };
            Some(ProcessNote::NotStopped {
                unit: unit.to_owned(),
                message: format!(
                    "mxv started {unit} and could not stop it after the failure: {}; \
                     `mxv down -w {workspace} {named}` {stops}",
                    printable(&reason)
                ),
            })
        })
        .collect()
}

/// Returns why the app of `target` may still run after the stop that
/// `report` describes, or `None` when phase stopped it or found it stopped.
fn left_running(report: &Report, target: &Target) -> Option<String> {
    let outcome = report
        .apps
        .iter()
        .find(|app| app.app == target.app)
        .map(|app| &app.outcome);
    let reason = match outcome {
        Some(AppOutcome::Stopped | AppOutcome::NotRunning) => return None,
        Some(AppOutcome::StopUncertain) => "the deadline passed while phase was stopping it",
        Some(AppOutcome::Left) => "phase left processes of it that it could not stop",
        Some(AppOutcome::KeptRunning { .. }) => "other running apps need it",
        Some(AppOutcome::Errored { message, .. }) => message,
        _ => "phase did not report that it stopped",
    };
    Some(reason.to_owned())
}

/// Returns what `up` waited for before the unit `unit` of `manifest` counted
/// as ready.
fn waited_for(workspace: &Workspace, manifest: &Manifest, unit: &str) -> Waited {
    let ready = manifest
        .processes
        .get(unit)
        .and_then(|process| process.ready.as_ref());
    match ready.map(|ready| &ready.check) {
        Some(ReadyCheck::Log(pattern)) => Waited::Log {
            pattern: pattern.as_str().to_owned(),
        },
        Some(ReadyCheck::Port(port)) => Waited::Port {
            port: port.clone(),
            number: workspace.ports.get(port).copied().unwrap_or_default(),
        },
        None if unit != PROVISION_APP && manifest.service_apps().iter().any(|app| app == unit) => {
            Waited::Service
        }
        // Any other unit that waits without a `ready` table is a oneshot,
        // and phase waits for it to exit.
        None => Waited::Exit,
    }
}

/// Returns the first app of `report` whose start failed, which ended `up`.
fn failed_app(report: &Report) -> Option<&AppReport> {
    report.apps.iter().find(|app| {
        matches!(
            app.outcome,
            AppOutcome::Failed { .. }
                | AppOutcome::Errored { .. }
                | AppOutcome::StartUncertain
                | AppOutcome::Left
        )
    })
}

/// Reports whether an app with `outcome` ran when `up` ended, before it stopped
/// what it had started.
const fn has_started(outcome: &AppOutcome) -> bool {
    matches!(
        outcome,
        AppOutcome::Started | AppOutcome::Restarted | AppOutcome::AlreadyRunning
    )
}

/// Returns the names of the apps of `report` that `up` did not reach, in order.
fn not_started(report: &Report) -> impl Iterator<Item = String> {
    report
        .apps
        .iter()
        .filter(|app| matches!(app.outcome, AppOutcome::NotStarted))
        .map(|app| app.app.as_str().to_owned())
}

/// Returns the last [`QUOTED_LINES`] lines of `text` that are not blank.
fn last_of(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(QUOTED_LINES)
        .map(str::to_owned)
        .collect();
    lines.reverse();
    lines
}

impl Runs {
    /// Starts the processes and containers `names` of `manifest`, or every
    /// one when `names` is empty, with their dependencies first, through
    /// phase. It allocates a host port for each named port that
    /// `workspace` does not hold yet, and saves the workspace's stable id
    /// and ports in `store`. `names` select as [`Manifest::selection`]
    /// says, so a service's name starts the services. When they select the
    /// services and no unit, phase runs a plan of mxv's own apps alone,
    /// which plans no process, and leaves every running process as it is.
    /// That plan leaves out a backend that this machine cannot start and
    /// that `names` do not select, such as one whose program is not on
    /// `PATH`. Any other `up` needs every backend.
    ///
    /// The secrets come from `passed`, which read them before the builds, and
    /// go when `up` returns. Before phase starts anything, `up` compares them
    /// with each unit's starmap file and approvals, and leaves out a unit that
    /// lost an approval or whose file changed.
    ///
    /// When an app dropped the database of its own service with `createdb`
    /// and created it again, `up` provisions once more, which repairs it.
    ///
    /// phase starts each unit after the units it depends on are ready, starts
    /// units that do not depend on each other together, and leaves one that
    /// already runs alone. A host process with a readiness
    /// check counts as ready when the check passes within its timeout, and
    /// one without counts as ready once it has run for phase's start grace.
    /// When a unit fails, `up` stops the units that it started from nothing,
    /// also those that are not ready yet, so either every selected unit runs
    /// or this run leaves none of its own running. A unit that `up` restarted
    /// keeps running.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when the lock that `passed` borrows is
    /// not the lock of `workspace`, the errors of [`Store::list`] and
    /// [`Store::update`], [`Error::NoFreePort`] when no port can be
    /// allocated, the errors of
    /// [`Runs::status`], the docker errors, [`Error::ProcessUnstartable`]
    /// for a process that cannot start, and [`Error::Phase`] for another
    /// failure of phase.
    ///
    /// The notes of `beside` receive a [`ProcessNote::ServiceLeftOut`] for each
    /// backend that `up` left out and that does not run, whether `up` succeeds
    /// or fails. When `up` fails after phase ran, they also receive the notes of the
    /// apps it reached, such as the processes it restarted, which keep
    /// running, and a warning for each app that it started and could not
    /// stop again. An `up` that succeeds puts its notes on each status. A
    /// [`ProcessNote::ExtensionOutdated`] is among the notes of either when
    /// phase reached the PostgreSQL server, whether or not it ran already.
    /// When the cancel flag that `passed` carries from [`Runs::build`] is
    /// set, phase stops what it started, and `up` returns [`Error::Phase`]
    /// with the code `phase::up::cancelled`.
    pub fn up(
        &self,
        passed: BuildsPassed<'_>,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        names: &[String],
        beside: &mut Beside,
    ) -> Result<UpOutcome, Error> {
        let (earlier, start) = (&mut beside.notes, &mut beside.failed);
        // The token says that the builds passed, and it borrows the lock
        // that `up` holds until it returns.
        let BuildsPassed {
            lock,
            mut withheld,
            mut secrets,
            cancel,
            built: _,
        } = passed;
        lock.check(&workspace.name)?;
        let selected = match manifest.selection(names) {
            Ok(selected) => selected,
            Err(unknown) => return Ok(UpOutcome::UnknownProcess(unknown.into_name())),
        };
        let order = &selected.units;
        let (id, built) = if selected.services_alone() {
            self.prepared_services(store, workspace, manifest, &selected.backends)?
        } else {
            let (id, built) = self.prepared(store, workspace, manifest)?;
            (id, built.map(|built| (built, Vec::new())))
        };
        let (built, services_left_out) = match built {
            Ok(built) => built,
            Err(unrunnable) => return Ok(UpOutcome::Unrunnable(unrunnable)),
        };
        earlier.extend(services_left_out);
        // The secrets were read before the builds, so they are compared once
        // more with the units' files and approvals. A unit whose required
        // secret has no value is left out, with the units that depend on it,
        // and every other unit starts.
        let reading = Reading {
            workspace,
            id: &id,
            manifest,
            starting: &Starting::up(names),
            order,
        };
        self.recheck_secrets(&reading, &mut secrets, &mut withheld);
        let ReadSecrets {
            values: secrets,
            notes: fell_back,
            unread,
            ..
        } = secrets;
        let blocked = blocked(manifest, order, &withheld);
        let starting = startable(manifest, names, order, &withheld);
        // A command line that names no unit, or names a service, starts
        // mxv's own apps too, as `Selection::All` would, but for a backend
        // that the plan leaves out.
        let mut chosen = starting.clone();
        if !selected.backends.is_empty() {
            match phase_plan::service_app_names(manifest) {
                Ok(apps) => {
                    chosen.extend(apps.into_iter().filter(|app| built.plan.app(app).is_some()));
                }
                Err(unrunnable) => return Ok(UpOutcome::Unrunnable(unrunnable)),
            }
        }
        let selected = if names.is_empty() && withheld.is_empty() {
            Selection::All
        } else {
            selection(&chosen)
        };
        // An empty selection means every unit to phase, so when every unit
        // that could start lacks a secret or needs one that does, nothing
        // goes to phase.
        if chosen.is_empty() && !withheld.is_empty() {
            let rows = self.phase_rows(workspace, Some(manifest))?;
            return Ok(UpOutcome::Withheld {
                statuses: Self::blocked_statuses(workspace, manifest, order, &blocked, &rows),
                withheld,
            });
        }
        let environment = WithSecrets {
            manifest: &built.environment,
            secrets: &secrets,
            unread: &unread,
        };
        let ready_wait: Duration = starting
            .iter()
            .filter_map(|name| {
                manifest
                    .processes
                    .get(name.as_str())
                    .and_then(|process| process.ready.as_ref())
            })
            .map(|ready| ready.timeout)
            .sum();
        let backends = u32::try_from(manifest.backends().len()).unwrap_or(u32::MAX);
        let ready_wait = if backends == 0 {
            ready_wait
        } else {
            ready_wait
                + phase_plan::BACKEND_READY_TIMEOUT * backends
                + phase_plan::PROVISION_TIMEOUT
        };
        self.provision_recreated(workspace, manifest, &manifest.backends())?;
        let now = clock::now();
        let deadlines = UpDeadlines::new(now + BUILD_WAIT, now + ready_wait + START_MARGIN);
        let report = self
            .telling_phase(workspace, manifest)
            .up(&built.plan, &selected, &environment, deadlines, &cancel)
            .map_err(|error| self.phase_error(&id, error))?;
        // The plan's notes of the selected units, such as the provided
        // variables it left unset, come before phase's notes.
        let mut planned: BTreeMap<String, Vec<ProcessNote>> = built
            .notes
            .iter()
            .filter(|(name, _)| starting.iter().any(|unit| unit.as_str() == *name))
            .map(|(name, notes)| (name.clone(), notes.clone()))
            .collect();
        for (name, notes) in fell_back {
            planned.entry(name).or_default().extend(notes);
        }
        let reached: BTreeSet<&str> = report.apps.iter().map(|app| app.app.as_str()).collect();
        if reached.contains(POSTGRES_APP) {
            planned.insert(POSTGRES_APP.to_owned(), built.extension_notes);
        }
        let failed = if cancel.is_cancelled() {
            Some(Err(Error::Phase {
                code: "phase::up::cancelled",
                message: "up was cancelled, so phase stopped what it had started".to_owned(),
            }))
        } else {
            *start = self.failed_start(workspace, manifest, &id, order, &report, &environment);
            self.failure(workspace, manifest, &id, &report).transpose()
        };
        if let Some(failed) = failed {
            earlier.extend(planned.into_values().flatten());
            earlier.extend(notes_of(&report).into_values().flatten());
            earlier.extend(self.roll_back_phase(workspace, manifest, &id, &report));
            return failed;
        }
        let rows = self.phase_rows(workspace, Some(manifest))?;
        let mut notes = notes_of(&report);
        // The apps of the services come first, when this `up` reached them.
        let mut shown: Vec<String> = manifest
            .service_apps()
            .into_iter()
            .filter(|name| reached.contains(name.as_str()))
            .collect();
        shown.extend(starting.into_iter().map(String::from));
        let mut statuses: Vec<ProcessStatus> = shown
            .iter()
            .map(|name| {
                let mut status =
                    Self::phase_unit_status(workspace, Some(manifest), name, rows.get(name));
                status.notes = planned.remove(name).unwrap_or_default();
                status.notes.extend(notes.remove(name).unwrap_or_default());
                status
            })
            .collect();
        if withheld.is_empty() {
            return Ok(UpOutcome::Up(statuses));
        }
        statuses.extend(Self::blocked_statuses(
            workspace, manifest, order, &blocked, &rows,
        ));
        Ok(UpOutcome::Withheld { statuses, withheld })
    }

    /// Returns the phase of these run files, which calls what
    /// [`Runs::with_wait_notice`] named for each unit of `manifest` and each of
    /// mxv's own apps that a start in `workspace` waits long for. The
    /// workspace holds its ports already.
    fn telling_phase(&self, workspace: &Workspace, manifest: &Manifest) -> Phase {
        let Some((after, tell)) = self.long_waits else {
            return self.phase.clone();
        };
        let units = manifest.start_order(&[]).unwrap_or_default();
        let waits: BTreeMap<String, Waited> = manifest
            .service_apps()
            .into_iter()
            .chain(units.iter().map(ToString::to_string))
            .map(|unit| {
                let waited = waited_for(workspace, manifest, &unit);
                (unit, waited)
            })
            .collect();
        let notice = WaitNotice::new(after, move |wait| {
            if let Some(waited) = waits.get(wait.app.as_str()) {
                tell(wait.app.as_str(), waited, wait.limit);
            }
        });
        self.phase.clone().with_wait_notice(notice)
    }

    /// Returns the status of each unit of `order` that `blocked` names,
    /// from `rows`, with a note that names the withheld unit it needs.
    pub(super) fn blocked_statuses(
        workspace: &Workspace,
        manifest: &Manifest,
        order: &[AppName],
        blocked: &BTreeMap<AppName, AppName>,
        rows: &BTreeMap<String, StatusRow>,
    ) -> Vec<ProcessStatus> {
        order
            .iter()
            .filter_map(|name| {
                let needs = blocked.get(name)?;
                let name = name.as_str();
                let row = rows.get(name);
                let mut status = Self::phase_unit_status(workspace, Some(manifest), name, row);
                // A unit that already ran is left as it was, and keeps
                // running.
                let message = if row.is_some_and(|row| row.state.may_run()) {
                    format!(
                        "kept running as it was, because it depends on {needs}, which lacks a secret"
                    )
                } else {
                    format!(
                        "did not start, because it depends on {needs}, which did not start for want of a secret"
                    )
                };
                status.notes.push(ProcessNote::NotStarted {
                    needs: needs.to_string(),
                    message,
                });
                Some(status)
            })
            .collect()
    }

    /// Returns the outcome of the first app of `report` that failed to
    /// start, or `None` when every app started or already ran.
    fn failure(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        report: &Report,
    ) -> Result<Option<UpOutcome>, Error> {
        if let Some(app) = failed_app(report) {
            let unit = app.app.as_str();
            match &app.outcome {
                AppOutcome::Failed {
                    problem,
                    started_by,
                    ..
                } => {
                    let log = self.phase_log(id, manifest, unit);
                    let needed_by = if started_by.is_this_operation() {
                        Vec::new()
                    } else {
                        self.dependants(workspace, manifest, id, unit)
                    };
                    let failed = Failed {
                        unit,
                        problem,
                        started_by: *started_by,
                        log,
                        needed_by,
                    };
                    return Ok(Some(self.start_problem(workspace, manifest, failed)?));
                }
                AppOutcome::Errored { code, message, .. } => {
                    return Err(if code == "phase::process::unstartable" {
                        Error::ProcessUnstartable {
                            process: unit.to_owned(),
                            source: io::Error::other(message.clone()),
                        }
                    } else {
                        errored(code, message)
                    });
                }
                AppOutcome::StartUncertain => {
                    return Err(Error::Phase {
                        code: "phase::start::uncertain",
                        message: format!(
                            "the deadline of up passed while phase was starting {unit}, so phase does not know whether it runs"
                        ),
                    });
                }
                AppOutcome::Left => {
                    let rows = self.phase_rows(workspace, Some(manifest))?;
                    return Ok(Some(UpOutcome::Left {
                        unstoppable: left(unit, app, rows.get(unit)),
                        not_started: not_started(report).collect(),
                    }));
                }
                AppOutcome::Started
                | AppOutcome::AlreadyRunning
                | AppOutcome::Restarted
                | AppOutcome::NotStarted
                | AppOutcome::Stopped
                | AppOutcome::Untouched
                | AppOutcome::NotRunning
                | AppOutcome::KeptRunning { .. }
                | AppOutcome::StopUncertain => {}
                _ => {}
            }
        }
        Ok(None)
    }

    /// Returns the outcome of the unit that `failed` to start.
    fn start_problem(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        failed: Failed<'_>,
    ) -> Result<UpOutcome, Error> {
        let Failed {
            unit,
            problem,
            started_by,
            log,
            needed_by,
        } = failed;
        let number = |port: &str| workspace.ports.get(port).copied().unwrap_or_default();
        Ok(match problem {
            StartProblem::PortTaken { port, holders, .. } => {
                let rows = self.phase_rows(workspace, Some(manifest))?;
                UpOutcome::PortTaken {
                    process: unit.to_owned(),
                    port: port.to_string(),
                    number: number(port.as_str()),
                    holders: rows
                        .iter()
                        .filter(|(_, row)| pid(row).is_some_and(|pid| holders.contains(&pid)))
                        .map(|(name, _)| name.clone())
                        .collect(),
                }
            }
            StartProblem::Exited { code, signal, .. } => {
                let (code, signal) = ended(log.is_some(), *code, *signal);
                UpOutcome::Exited {
                    process: unit.to_owned(),
                    code,
                    signal,
                    log,
                    started_by,
                }
            }
            StartProblem::ForeignListener { port, holders, .. } => UpOutcome::ForeignListener {
                process: unit.to_owned(),
                port: port.to_string(),
                number: number(port.as_str()),
                pid: holders.first().copied(),
                log,
                started_by,
                needed_by,
            },
            StartProblem::NotReady { waited, .. } => {
                let ready = manifest
                    .processes
                    .get(unit)
                    .and_then(|process| process.ready.as_ref());
                UpOutcome::NotReady {
                    process: unit.to_owned(),
                    waited: waited_for(workspace, manifest, unit),
                    timeout: ready.map_or(*waited, |ready| ready.timeout),
                    log,
                    started_by,
                    needed_by,
                }
            }
            _ => {
                return Err(Error::Phase {
                    code: "phase::start::failed",
                    message: format!("phase could not start {unit}"),
                });
            }
        })
    }

    /// Returns what the start of the first app of `report` that failed leaves
    /// to say, or `None` when none failed. `order` holds the units of
    /// `manifest` that `up` was to start, and `environment` the secret values
    /// that the lines of the app's log hide. The caller calls it before it
    /// stops what `up` started, while phase still says which oneshot runs.
    fn failed_start(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        order: &[AppName],
        report: &Report,
        environment: &WithSecrets<'_>,
    ) -> Option<FailedStart> {
        let failed = failed_app(report)?;
        let unit = &failed.app;
        let ran = |name: &AppName| {
            report
                .apps
                .iter()
                .any(|app| app.app == *name && has_started(&app.outcome))
        };
        let rows = self
            .phase_rows(workspace, Some(manifest))
            .unwrap_or_default();
        let may_run = |name: &str| rows.get(name).is_none_or(|row| row.state.may_run());
        Some(FailedStart {
            unit: unit.to_string(),
            last_lines: self.last_lines(id, failed, environment),
            not_started: order
                .iter()
                .filter(|name| *name != unit && !ran(name))
                .map(ToString::to_string)
                .collect(),
            stopped: started_from_nothing(report)
                .into_iter()
                .map(|target| target.app.to_string())
                .filter(|name| match manifest.processes.get(name.as_str()) {
                    // Nothing stops a oneshot that ran to its end.
                    Some(process) => !process.oneshot || may_run(name),
                    None => false,
                })
                .collect(),
        })
    }

    /// Returns the last [`QUOTED_LINES`] lines, but for blank ones, that the
    /// host process of the app `failed` wrote in the start that failed, with each
    /// secret that `environment` knows hidden. It returns none when they cannot
    /// be read, and when this operation did not start the process: `up` may not
    /// know the secrets of a unit that an earlier operation started.
    fn last_lines(
        &self,
        id: &WorkspaceId,
        failed: &AppReport,
        environment: &WithSecrets<'_>,
    ) -> Vec<String> {
        self.phase
            .log_of_failed_start(id, failed)
            .map(|written| last_of(&environment.masks().hide(&written)))
            .unwrap_or_default()
    }

    /// Returns the log file that phase's keeper gives the host process
    /// `unit`, which is a process of `manifest` or one of mxv's own host
    /// apps, such as [`PROVISION_APP`] or `mxv-aws`, when the manifest
    /// declares services that need it, or `None` for a container, whose
    /// log comes from `docker logs`.
    fn phase_log(&self, id: &WorkspaceId, manifest: &Manifest, unit: &str) -> Option<PathBuf> {
        let own = (unit == PROVISION_APP && !manifest.services.is_empty())
            || manifest
                .backends()
                .iter()
                .any(|backend| backend.app() == unit);
        if !own && !manifest.processes.contains_key(unit) {
            return None;
        }
        Some(
            self.phase
                .state_dir()
                .join("logs")
                .join(id.as_str())
                .join(format!("{unit}.{MAIN}.log")),
        )
    }

    /// Stops the apps that a failed `up` started from nothing, as its
    /// `report` names them, and returns a warning for each one that phase
    /// did not stop. An app that `up` restarted ran before it, so that app
    /// keeps running. The caller reports the failure that stopped `up`, and
    /// `mxv down` stops what the warnings name.
    fn roll_back_phase(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        report: &Report,
    ) -> Vec<ProcessNote> {
        let started = started_from_nothing(report);
        if started.is_empty() {
            return Vec::new();
        }
        let deadline = clock::now() + self.stop_wait(started.len());
        let down = self
            .phase
            .down(id, &Selection::only(started.clone()), deadline)
            .map_err(|error| error.to_string());
        unstopped(&workspace.name, &started, down, |unit| {
            self.dependants(workspace, manifest, id, unit)
        })
    }
}

#[cfg(test)]
#[path = "not_started/tests.rs"]
mod not_started_tests;

#[cfg(test)]
#[path = "start_problem/tests.rs"]
mod start_problem_tests;
