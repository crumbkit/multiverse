//! Secret approval, reading, and post-build refresh for `build` and `up`:
//!
//! - Finds the secrets a start needs that no person has granted ([`SecretAsk`],
//!   [`SecretAsks`]) and records a person's yes ([`Runs::grant_secrets`]).
//! - Reads the approved secrets into memory before the first build
//!   ([`ReadSecrets`]), so a person unlocks 1Password once and no build ever
//!   receives a secret value.
//! - Compares what was read against each unit's starmap file and approvals
//!   after the builds ([`Runs::refresh_secrets`]) and once more right before
//!   `up` starts the units (`Runs::recheck_secrets`), dropping values whose
//!   approvals were revoked or whose declarations changed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use phase::{AppName, PhaseError, SecretRead, SecretRequest, WorkspaceId};

use super::{Admission, BeforeBuilds, BuildsPassed, Starting, Unapproved};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::secrets::{
    Allowed, AskedSecret, Consumer, HostReader, ReadAs, Resolved, SECRET_WAIT, SecretFailure,
    SecretValues, UnitSecrets, Unlock, renew,
};
use crate::phase_plan::{self, Built, Unrunnable};
use crate::record::Workspace;
use crate::runs::phased::app;
use crate::runs::phased::down::startable;
use crate::runs::phased::grants::{Granted, Holding};
use crate::runs::{GrantRepository, ProcessNote, Runs};
use crate::store::Store;

/// What [`Runs::secret_granting`] and [`Runs::task_secret_granting`] found: what
/// a person is asked, and the repositories that they could not compare.
///
/// [`Runs::secret_granting`]: crate::Runs::secret_granting
/// [`Runs::task_secret_granting`]: crate::Runs::task_secret_granting
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct SecretAsks {
    /// The secrets that no person granted.
    pub asks: Vec<SecretAsk>,
    /// Each repository whose secret grant file cannot be read, once, with the
    /// failure. None of its secrets counts as granted, and `asks` holds none of
    /// them.
    pub unread: Vec<(GrantRepository, Error)>,
}

impl SecretAsks {
    /// Adds what `other` found, such as that of the tasks beside the units. An ask
    /// of a repository that has one stands beside it.
    pub fn add(&mut self, other: Self) {
        self.asks.extend(other.asks);
        for (repository, error) in other.unread {
            self.add_unread(repository, error);
        }
    }

    /// Adds the failure to read the secret grant file of `repository`, once.
    pub(in crate::runs::phased) fn add_unread(
        &mut self,
        repository: GrantRepository,
        error: Error,
    ) {
        let mut known = self.unread.iter();
        if !known.any(|(known, _)| known.same_grant(&repository)) {
            self.unread.push((repository, error));
        }
    }
}

/// The secrets that the host units or a task of a repository read and that no
/// person has granted, which [`Runs::secret_granting`] and
/// [`Runs::task_secret_granting`] return. Only [`Runs::grant_secrets`] adds them
/// to the repository's secret grant.
///
/// [`Runs::secret_granting`]: crate::Runs::secret_granting
/// [`Runs::task_secret_granting`]: crate::Runs::task_secret_granting
/// [`Runs::grant_secrets`]: crate::Runs::grant_secrets
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretAsk {
    /// The repository, whose grant the units and tasks share.
    repository: GrantRepository,
    /// The reads that a yes grants, by the name of the entry.
    reads: BTreeMap<AppName, SecretRequest>,
    /// Each secret, for the question, in the units' start order. A unit has the
    /// name that the repository gives it.
    secrets: Vec<AskedSecret>,
}

impl SecretAsk {
    /// Returns the ask of `missing`, the reads of `unit` that no person granted
    /// in the repository of `holding`.
    pub(in crate::runs::phased) fn of(
        holding: Holding,
        unit: &UnitSecrets,
        missing: SecretRequest,
    ) -> Self {
        let mut secrets = unit.asked(&missing);
        for asked in &mut secrets {
            if let Consumer::Unit(name) = &mut asked.consumer {
                *name = holding.entry.to_string();
            }
        }
        Self {
            repository: holding.repository,
            reads: BTreeMap::from([(holding.entry, missing)]),
            secrets,
        }
    }

    /// Adds `self` to the ask of the same repository in `asks`, or beside them.
    fn add_to(self, asks: &mut Vec<Self>) {
        if !asks.iter_mut().any(|mine| mine.merge(&self)) {
            asks.push(self);
        }
    }

    /// Returns the repository whose secret grant a yes widens.
    #[must_use]
    pub const fn grant_repository(&self) -> &GrantRepository {
        &self.repository
    }

    /// Returns each secret that the question names: the unit or task, the
    /// variable, the store, the reference and the file that names it.
    #[must_use]
    pub fn secrets(&self) -> &[AskedSecret] {
        &self.secrets
    }

    /// Adds each read of `other` that this ask lacks when `other` is the ask
    /// of the same repository, such as that of another workspace that contains
    /// it, and reports whether it did. A secret that either of the two requires
    /// is required. The ask of another repository changes nothing.
    pub fn merge(&mut self, other: &Self) -> bool {
        if !self.repository.same_grant(&other.repository) {
            return false;
        }
        for (entry, request) in &other.reads {
            let mine = self.reads.get(entry).map_or(&[][..], SecretRequest::reads);
            let added = request.reads().iter().filter(|read| !mine.contains(read));
            let reads: Vec<_> = mine.iter().chain(added).cloned().collect();
            self.reads.insert(entry.clone(), SecretRequest::from(reads));
        }
        for asked in &other.secrets {
            if let Some(mine) = self.secrets.iter_mut().find(|mine| mine.same_read(asked)) {
                mine.required |= asked.required;
                continue;
            }
            // The secrets of one unit or task stand together.
            let last = self
                .secrets
                .iter()
                .rposition(|mine| mine.consumer.same_entry(&asked.consumer));
            let at = last.map_or(self.secrets.len(), |last| last.saturating_add(1));
            self.secrets.insert(at, asked.clone());
        }
        true
    }
}

/// What the check of a start's secret grants found.
pub(super) struct Checked {
    /// The failure of each unit that does not start.
    pub(super) withheld: Vec<SecretFailure>,
    /// Every secret that no person granted, optional ones included, with the
    /// secrets of one unit together, in start order.
    pub(super) missing: Vec<AskedSecret>,
}

/// What a command read of its units' secrets.
#[derive(Debug)]
pub(in crate::runs::phased) struct ReadSecrets {
    /// The values of each unit that was read.
    pub(in crate::runs::phased) values: SecretValues,
    /// What each of those units declared and was granted at the read.
    read_as: BTreeMap<AppName, ReadAs>,
    /// A warning for each variable that fell back, under its unit.
    pub(in crate::runs::phased) notes: BTreeMap<String, Vec<ProcessNote>>,
    /// The apps whose secrets were not read because phase leaves them
    /// running, each with one secret variable it declares.
    pub(in crate::runs::phased) unread: BTreeMap<AppName, String>,
    /// The command's wait for the unlock, which a later read continues.
    unlock: Unlock,
}

impl ReadSecrets {
    /// Returns the secrets of a command that read none yet, whose units
    /// together wait `wait` for the unlock.
    pub(super) const fn none(wait: Duration) -> Self {
        Self {
            values: SecretValues::none(),
            read_as: BTreeMap::new(),
            notes: BTreeMap::new(),
            unread: BTreeMap::new(),
            unlock: Unlock::new(wait),
        }
    }

    /// Notes that phase leaves `app` running, whose secrets are `secrets`, so
    /// that nothing reads them.
    fn leave_unread(&mut self, app: AppName, secrets: &UnitSecrets) {
        if let Some(variable) = secrets.names().next() {
            self.unread.insert(app, variable.to_owned());
        }
    }

    /// Drops what was read of each unit that `starts` leaves out.
    fn keep(&mut self, starts: &[AppName]) {
        self.values.keep(starts);
        self.read_as.retain(|app, _| starts.contains(app));
        self.notes
            .retain(|unit, _| starts.iter().any(|app| app.as_str() == unit));
    }
}

/// The start that a command makes, whose secrets are read.
pub(in crate::runs::phased) struct Reading<'a> {
    /// The workspace.
    pub(in crate::runs::phased) workspace: &'a Workspace,
    /// Its stable id.
    pub(in crate::runs::phased) id: &'a WorkspaceId,
    /// Its manifest.
    pub(in crate::runs::phased) manifest: &'a Manifest,
    /// The units that the command names, and whether it restarts them.
    pub(in crate::runs::phased) starting: &'a Starting<'a>,
    /// The selected units and their dependencies, in start order.
    pub(in crate::runs::phased) order: &'a [AppName],
}

impl Reading<'_> {
    /// Returns the units that the command builds and starts while it leaves out
    /// those of `withheld`.
    pub(super) fn startable(&self, withheld: &[SecretFailure]) -> Vec<AppName> {
        startable(self.manifest, self.starting.names, self.order, withheld)
    }
}

/// A unit whose secrets are read.
struct ToRead {
    /// The unit's app.
    app: AppName,
    /// The unit's secrets.
    secrets: UnitSecrets,
    /// The references of them that a person granted, and the values that an
    /// earlier read of the command gave.
    allowed: Allowed,
}

/// Returns `missing`, in which the secrets of one unit stand together, by unit,
/// with whether the command starts the unit, as `starts` says, and whether it
/// runs, as `runs` says.
pub(super) fn unapproved<'a>(
    missing: &'a [AskedSecret],
    starts: &[AppName],
    runs: &[String],
) -> Vec<Unapproved<'a>> {
    missing
        .chunk_by(|one, next| one.consumer == next.consumer)
        .map(|secrets| {
            let unit = secrets.first().map_or("", |asked| asked.consumer.entry());
            Unapproved {
                secrets,
                starts: starts.iter().any(|app| app.as_str() == unit),
                runs: runs.iter().any(|name| name == unit),
            }
        })
        .collect()
}

/// Returns the reason of a secret whose grant file phase could not read, for
/// `error`.
pub(in crate::runs::phased) fn unreadable(error: &PhaseError) -> String {
    format!("the secret grant file cannot be read: {error}")
}

/// Returns the references that the unit `secrets`, whose app is `app`, reads
/// and that a person granted, as `granted` reads them.
fn granted_reads(
    reading: &Reading<'_>,
    granted: &mut Granted<'_>,
    app: &AppName,
    secrets: &UnitSecrets,
) -> Result<Vec<SecretRead>, PhaseError> {
    let mut reads = secrets.reads();
    if reads.is_empty() {
        return Ok(reads);
    }
    let holding = Holding::of_unit(reading.workspace, reading.id, reading.manifest, app);
    if let Some(missing) = granted.missing(&holding, reads.clone())? {
        reads.retain(|read| !missing.reads().contains(read));
    }
    Ok(reads)
}

impl Runs {
    /// Returns the secret and generated variables of each host unit of
    /// `order` in `workspace`'s `manifest`, or why they cannot be planned,
    /// such as a starmap file that cannot be read. A unit without any is
    /// left out.
    fn planned_secrets(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Vec<Result<UnitSecrets, Unrunnable>> {
        let inputs = self.inputs(workspace, id, manifest);
        order
            .iter()
            .filter_map(|name| {
                let process = manifest.processes.get(name)?;
                phase_plan::secrets::of_unit(&inputs, name.as_str(), process).transpose()
            })
            .collect()
    }

    /// Returns the secrets of [`Runs::planned_secrets`]. A unit whose
    /// secrets cannot be planned is left out, because the plan reports it.
    pub(super) fn unit_secrets(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Vec<UnitSecrets> {
        let planned = self.planned_secrets(workspace, id, manifest, order);
        planned.into_iter().flatten().collect()
    }

    /// Returns the secrets that the host units `names` of `workspace`'s
    /// `manifest` select, with their dependencies, or every unit when
    /// `names` is empty, read and no person has granted, one ask for each
    /// repository that they belong to, in name order, or the reason that the
    /// secrets of a unit cannot be planned. There is no ask when the grants cover
    /// them. A repository whose secret grant file cannot be read stands apart
    /// with its failure and keeps no other one from its ask. `id` is the workspace's stable id. It writes
    /// nothing and reads no secret. A manifest whose unit names are unknown
    /// asks nothing here, because `Runs::build` names the unknown one.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] when the secrets of a unit cannot be planned.
    pub fn secret_granting(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<SecretAsks, Unrunnable> {
        let mut found = SecretAsks::default();
        let Ok(selected) = manifest.selection(names) else {
            return Ok(found);
        };
        let planned = self.planned_secrets(workspace, id, manifest, &selected.units);
        let units = planned
            .into_iter()
            .collect::<Result<Vec<UnitSecrets>, _>>()?;
        let mut granted = Granted::new(self);
        for unit in units.iter().filter(|unit| !unit.reads().is_empty()) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            let holding = Holding::of_unit(workspace, id, manifest, &app);
            match granted.missing(&holding, unit.reads()) {
                Ok(Some(missing)) => {
                    SecretAsk::of(holding, unit, missing).add_to(&mut found.asks);
                }
                Ok(None) => {}
                Err(error) => found.add_unread(holding.repository, self.phase_error(id, error)),
            }
        }
        found.asks.sort_by(|left, right| {
            let order = left.grant_repository().order();
            order.cmp(&right.grant_repository().order())
        });
        Ok(found)
    }

    /// Adds what `ask` names to the secret grant of its repository, which
    /// mxv calls only after a person at a terminal answered yes. It covers
    /// every workspace that contains the repository, for the unit and the reference
    /// that each entry names.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GrantsBusy`] when another grant holds the secret
    /// grant file's lock, [`Error::Unwritable`] when it cannot be written,
    /// and [`Error::Phase`] when it cannot be read.
    pub fn grant_secrets(&self, ask: &SecretAsk) -> Result<(), Error> {
        self.phase
            .grant_secrets(
                ask.grant_repository().scope(),
                &ask.reads,
                clock::wall_now(),
            )
            .map(drop)
            .map_err(|error| Error::of_phase(error, PathBuf::new()))
    }

    /// Returns the failure of each host unit of `order` whose manifest
    /// `env` writes a value for one of its secrets, then of each other
    /// unit whose required secret no person granted, or that reads a
    /// reference when the secret grant file of its repository cannot be
    /// read. Beside them it returns every secret that no person granted. It
    /// writes nothing.
    pub(super) fn secrets_checked(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Checked {
        let inputs = self.inputs(workspace, id, manifest);
        let withheld = order
            .iter()
            .filter_map(|name| {
                let process = manifest.processes.get(name)?;
                phase_plan::secrets::set_in_manifest(&inputs, name.as_str(), process, manifest)
            })
            .collect();
        let mut checked = Checked {
            withheld,
            missing: Vec::new(),
        };
        let units: Vec<UnitSecrets> = self
            .unit_secrets(workspace, id, manifest, order)
            .into_iter()
            .filter(|unit| {
                !checked
                    .withheld
                    .iter()
                    .any(|failure| failure.consumer.is_unit(unit.unit()))
            })
            .collect();
        let mut granted = Granted::new(self);
        for unit in units.iter().filter(|unit| !unit.reads().is_empty()) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            let holding = Holding::of_unit(workspace, id, manifest, &app);
            let missing = match granted.missing(&holding, unit.reads()) {
                Ok(Some(missing)) => missing,
                Ok(None) => continue,
                Err(error) => {
                    let failure = unit.unreadable(&unreadable(&error), manifest);
                    checked.withheld.extend(failure);
                    continue;
                }
            };
            // A warning names the unit as the workspace does.
            let missing = unit.asked(&missing);
            let failure = unit.not_granted(&missing, manifest);
            checked.withheld.extend(failure);
            checked.missing.extend(missing);
        }
        checked
    }

    /// Reads into `read` the secret and generated variables of `units`, in
    /// start order, as [`Runs::read_units`] does, but for a unit whose app
    /// `left_alone` names, which `read` then names as unread. A unit that needs
    /// a reference is added to `withheld` when the secret grant file of its
    /// repository cannot be read.
    pub(super) fn read_secrets(
        &self,
        reading: &Reading<'_>,
        units: Vec<UnitSecrets>,
        left_alone: &BTreeSet<AppName>,
        read: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
        tell: impl FnOnce(&BeforeBuilds<'_>),
    ) {
        let mut granted = Granted::new(self);
        let mut to_read = Vec::new();
        for secrets in units {
            let Some(app) = app(secrets.unit()) else {
                continue;
            };
            if left_alone.contains(&app) {
                read.leave_unread(app, &secrets);
                continue;
            }
            let granted = match granted_reads(reading, &mut granted, &app, &secrets) {
                Ok(granted) => granted,
                Err(error) => {
                    let failure = secrets.unreadable(&unreadable(&error), reading.manifest);
                    if let Some(failure) = failure {
                        withheld.push(failure);
                        continue;
                    }
                    Vec::new()
                }
            };
            let allowed = Allowed {
                granted,
                ..Allowed::default()
            };
            to_read.push(ToRead {
                app,
                secrets,
                allowed,
            });
        }
        self.read_units(reading, to_read, read, withheld, tell);
    }

    /// Reads into `read` the secret and generated variables of `to_read`, in
    /// start order, but for the values that mxv holds. It first calls `tell`
    /// when it reads 1Password. A unit whose required secret cannot be read is
    /// added to `withheld`, and each variable that fell back adds a warning under
    /// its unit. A unit that no longer starts, because it or a unit that it
    /// depends on is withheld, is not read.
    fn read_units(
        &self,
        reading: &Reading<'_>,
        to_read: Vec<ToRead>,
        read: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
        tell: impl FnOnce(&BeforeBuilds<'_>),
    ) {
        let asking: Vec<&str> = to_read
            .iter()
            .filter(|unit| unit.secrets.asks_one_password(&unit.allowed))
            .map(|unit| unit.app.as_str())
            .collect();
        if let Some(wait) = read.unlock.wait()
            && !asking.is_empty()
        {
            tell(&BeforeBuilds::Unlocking {
                units: &asking,
                wait,
            });
        }
        let stores = self.stores.resolvers(&self.caller);
        let resolvers: Vec<&dyn starmap_resolve::Resolver> =
            stores.iter().map(AsRef::as_ref).collect();
        // One reader for every unit, so mxv runs `gh` or `aws` at most once
        // here for a host or profile that several units read.
        let host = HostReader::new(&self.caller);
        for unit in to_read {
            // The units are in start order, so `withheld` already names
            // each unit that this one depends on and that lacks a secret.
            if !reading.startable(withheld).contains(&unit.app) {
                continue;
            }
            let resolved = unit.secrets.resolve(
                reading.id,
                &resolvers,
                &host,
                &unit.allowed,
                &read.unlock,
                reading.manifest,
            );
            match resolved {
                Resolved::Ready {
                    values: found,
                    notes: fell_back,
                } => {
                    // A second read of the unit replaces what the first one
                    // found, its warnings included.
                    read.notes.insert(unit.app.as_str().to_owned(), fell_back);
                    let read_as = ReadAs::of(&unit.secrets, &unit.allowed.granted);
                    read.read_as.insert(unit.app.clone(), read_as);
                    read.values.insert(unit.app, found);
                }
                Resolved::Failed(failure) => withheld.push(failure),
            }
        }
        // A unit that was read and that only a withheld unit needs does not
        // start, so its values go at once.
        read.keep(&reading.startable(withheld));
    }

    /// Returns the units that phase leaves running while it starts `built` for
    /// `starting`: those that run and whose plan and compared values did not
    /// change, which phase finds out without a secret, without the ones that a
    /// restart stops first. When phase cannot say, it returns none, and every
    /// unit's secrets are read.
    pub(super) fn left_alone(&self, built: &Built, starting: &Starting<'_>) -> BTreeSet<AppName> {
        let mut left = self
            .phase
            .left_alone(&built.plan, &built.environment)
            .unwrap_or_default();
        if starting.restart {
            left.retain(|app| {
                !starting.names.is_empty()
                    && !starting.names.iter().any(|name| name == app.as_str())
            });
        }
        left
    }

    /// Brings the secrets that `passed` carries up to date once its builds have
    /// ended, before anything stops or starts.
    ///
    /// It compares each unit's starmap file and approvals with those of the
    /// read. A unit that declares or may read something else has only that read
    /// again. When a required secret has no approval any more, or the new one
    /// has none, or it cannot be read, the unit joins those that do not start,
    /// and its values are dropped. A unit that ran when its secrets were to be
    /// read and that has ended since is read now, under what is left of the
    /// command's wait. When a build ran, the credentials of each AWS profile are
    /// read again, because they expire, and the first ones stay with a warning
    /// when that fails.
    ///
    /// A host calls it while its own signal handling lets a signal end the
    /// program, because a person may have to unlock 1Password again. Without
    /// the call, [`Runs::up`] refuses a unit that ended or changed meanwhile.
    /// `starting` is what [`Runs::build`] received.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when the lock that `passed` borrows is not
    /// the lock of `workspace`, the errors of [`Store::update`] and
    /// [`Runs::status`], and [`Error::NoFreePort`] when no port can be
    /// allocated.
    pub fn refresh_secrets(
        &self,
        passed: &mut BuildsPassed<'_>,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        starting: &Starting<'_>,
        admission: &mut dyn Admission,
    ) -> Result<(), Error> {
        passed.lock.check(&workspace.name)?;
        let Ok(selected) = manifest.selection(starting.names) else {
            // `up` names the unknown unit.
            return Ok(());
        };
        let BuildsPassed {
            secrets,
            withheld,
            built,
            ..
        } = passed;
        if secrets.unread.is_empty() && secrets.read_as.is_empty() && !*built {
            return Ok(());
        }
        let (id, plan) = self.prepared(store, workspace, manifest)?;
        let Ok(plan) = plan else {
            // `up` reports a plan that phase cannot run.
            return Ok(());
        };
        let reading = Reading {
            workspace,
            id: &id,
            manifest,
            starting,
            order: &selected.units,
        };
        let left = self.left_alone(&plan, starting);
        let (same, changed) = self.compared(&reading, &left, secrets, withheld, admission)?;
        if *built {
            self.renew_profiles(&same, secrets);
        }
        self.read_units(&reading, changed, secrets, withheld, |told| {
            admission.before_builds(told, false);
        });
        Ok(())
    }

    /// Returns the units of `reading` whose held values still hold, and those
    /// that must be read, each with what it may read now. A unit of `left`,
    /// which phase leaves running, is in neither. A unit that lacks an approval
    /// or whose approvals cannot be read is added to `withheld`, and `admission`
    /// hears of each approval that is missing now and was not before.
    fn compared(
        &self,
        reading: &Reading<'_>,
        left: &BTreeSet<AppName>,
        secrets: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
        admission: &mut dyn Admission,
    ) -> Result<(Vec<ToRead>, Vec<ToRead>), Error> {
        let mut starts = reading.startable(withheld);
        starts.retain(|app| !left.contains(app));
        let Checked {
            withheld: lacking,
            mut missing,
        } = self.secrets_checked(reading.workspace, reading.id, reading.manifest, &starts);
        let mut grants = Granted::new(self);
        let (mut same, mut changed) = (Vec::new(), Vec::new());
        for unit in self.unit_secrets(
            reading.workspace,
            reading.id,
            reading.manifest,
            &reading.startable(withheld),
        ) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            if left.contains(&app) {
                secrets.leave_unread(app, &unit);
                continue;
            }
            secrets.unread.remove(&app);
            let before = secrets.read_as.get(&app);
            // A file that cannot be read grants nothing, and `lacking` says so.
            let granted = granted_reads(reading, &mut grants, &app, &unit).unwrap_or_default();
            let now = ReadAs::of(&unit, &granted);
            let held = before.map(|before| before.still_held(&now, secrets.values.of(&app)));
            let units = if before == Some(&now) {
                &mut same
            } else {
                &mut changed
            };
            units.push(ToRead {
                app,
                secrets: unit,
                allowed: Allowed {
                    granted,
                    held: held.unwrap_or_default(),
                },
            });
        }
        // What an unchanged unit lacks was told before the builds.
        missing.retain(|asked| {
            changed
                .iter()
                .any(|unit| asked.consumer.is_unit(unit.app.as_str()))
        });
        withheld.extend(lacking);
        let starts = reading.startable(withheld);
        changed.retain(|unit| starts.contains(&unit.app));
        if !missing.is_empty() {
            let runs = self.running(reading.workspace)?;
            admission.before_builds(
                &BeforeBuilds::NotGranted(&unapproved(&missing, &starts, &runs)),
                false,
            );
        }
        // The values of a unit that lost its approval, and of one that no
        // longer declares a secret, go before anything else is read.
        let mut holds = starts;
        holds.retain(|app| {
            let mut units = same.iter().chain(&changed);
            units.any(|unit| unit.app == *app)
        });
        secrets.keep(&holds);
        Ok((same, changed))
    }

    /// Reads the AWS profiles of `units` again, and keeps the first credentials
    /// of a profile that gives none now, with a warning under the unit.
    fn renew_profiles(&self, units: &[ToRead], secrets: &mut ReadSecrets) {
        let host = HostReader::new(&self.caller);
        for unit in units {
            if let Some(values) = secrets.values.of_mut(&unit.app) {
                let deadline = clock::now() + SECRET_WAIT;
                let granted = &unit.allowed.granted;
                let kept: Vec<ProcessNote> = renew(&unit.secrets, &host, granted, values, deadline);
                let notes = secrets.notes.entry(unit.app.as_str().to_owned());
                notes.or_default().extend(kept);
            }
        }
    }

    /// Compares `secrets` with what the units of `reading` declare and may read
    /// right before they start, and adds to `withheld` each unit that lacks an
    /// approval now or whose values may be of another file, whose values it
    /// drops. It reads no secret. A unit that `secrets` names as unread is left
    /// to the environment source, which refuses it when phase starts it.
    pub(in crate::runs::phased) fn recheck_secrets(
        &self,
        reading: &Reading<'_>,
        secrets: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
    ) {
        let mut starts = reading.startable(withheld);
        starts.retain(|app| !secrets.unread.contains_key(app));
        let checked =
            self.secrets_checked(reading.workspace, reading.id, reading.manifest, &starts);
        withheld.extend(checked.withheld);
        let mut grants = Granted::new(self);
        let mut holds = Vec::new();
        for unit in self.unit_secrets(reading.workspace, reading.id, reading.manifest, &starts) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            if withheld
                .iter()
                .any(|failure| failure.consumer.is_unit(unit.unit()))
            {
                continue;
            }
            // A file that cannot be read grants nothing, and `withheld` says so.
            let granted = granted_reads(reading, &mut grants, &app, &unit).unwrap_or_default();
            let now = ReadAs::of(&unit, &granted);
            if secrets
                .read_as
                .get(&app)
                .is_some_and(|before| before.covers(&now))
            {
                holds.push(app);
            } else {
                withheld.extend(unit.changed(reading.manifest));
            }
        }
        secrets.keep(&holds);
    }
}

#[cfg(test)]
#[path = "secrets/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "read/tests.rs"]
mod read_tests;

#[cfg(test)]
#[path = "refresh/tests.rs"]
mod refresh_tests;
