//! The secrets of one unit or task: what a person is asked to grant, what fails
//! when no one did, what was read for change/revocation checks, AWS credential
//! renewal after builds, and the values once they are read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;

use phase::{SecretRead, SecretRequest, WorkspaceId};
use starmap::{Bindings, Bound, Mode, Secret, Source, Spec};
use starmap_resolve::{Context, Places, Resolver, resolve};

use super::declared::{Declared, Fallback, keeping};
use super::problem::{describe, sign_in_table};
use super::stores::{Guarded, keychain_app, keychain_workspace};
use super::{
    Consumer, HostReader, KeychainItem, SECRET_WAIT, SecretFailure, SecretProblem, SecretSource,
    TaskConsumer, Unlock, sources,
};
use crate::clock;
use crate::lookup::TaskHome;
use crate::manifest::{HostSource, Manifest, Process, Task, TaskName};
use crate::name::quoted;
use crate::phase_plan::{Inputs, Unrunnable, UnrunnableKind, placed, provided};
use crate::record::Workspace;
use crate::runs::ProcessNote;

/// One secret that a person is asked to let mxv read: the unit or task that
/// reads it, the variable, the store and the reference, and the file that names
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedSecret {
    /// The unit or the task that reads it.
    pub consumer: Consumer,
    /// The variable.
    pub variable: String,
    /// The store, such as `1password`.
    pub store: String,
    /// The reference.
    pub reference: String,
    /// Where the value comes from, which the question names.
    pub source: SecretSource,
    /// The file that chose the reference: the starmap file that names it,
    /// the workspace manifest whose `[deployed.*]` table gives it, or the
    /// `mxv.toml` whose `[secrets.*]` table names its source.
    pub file: PathBuf,
    /// Whether the unit does not start, or the task does not run, without the
    /// value.
    pub required: bool,
}

impl AskedSecret {
    /// Reports whether `other`, an ask of the same repository, needs the same
    /// approval: it reads the same reference from the same store into the same
    /// variable of a unit or a task whose entry has the same name.
    #[must_use]
    pub fn same_read(&self, other: &Self) -> bool {
        self.consumer.same_entry(&other.consumer)
            && self.variable == other.variable
            && self.store == other.store
            && self.reference == other.reference
    }
}

/// The secret and generated variables of one host process's starmap file, or
/// those that a task lists.
#[derive(Debug)]
pub(crate) struct UnitSecrets {
    /// The unit or the task.
    pub(super) consumer: Consumer,
    /// The file's spec.
    pub(super) spec: Spec,
    /// The directory that its source is.
    pub(super) source: PathBuf,
    /// Each variable, in the spec's order.
    pub(super) declared: Vec<Declared>,
    /// A warning for each `[secrets.*]` source table that the unit's file
    /// does not read through, which `resolve` gives with the unit's notes.
    pub(super) notes: Vec<ProcessNote>,
}

impl UnitSecrets {
    /// Returns the unit's name, or for a task the name of its grant entries,
    /// which no unit has.
    pub(crate) fn unit(&self) -> &str {
        self.consumer.entry()
    }

    /// Returns the unit or the task.
    pub(crate) const fn consumer(&self) -> &Consumer {
        &self.consumer
    }

    /// Returns the names of the variables.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.declared.iter().map(|declared| declared.name.as_str())
    }

    /// Returns the name of each variable, in name order, and whether a task that
    /// lists it can receive it.
    pub(crate) fn for_tasks(&self) -> Vec<(String, bool)> {
        let declared = self.declared.iter();
        let mut names: Vec<(String, bool)> = declared
            .map(|declared| (declared.name.as_str().to_owned(), declared.for_tasks))
            .collect();
        names.sort();
        names
    }

    /// Returns each reference that the unit reads, which a person grants.
    pub(crate) fn reads(&self) -> Vec<SecretRead> {
        self.declared.iter().filter_map(Declared::read).collect()
    }

    /// Returns each secret of `missing`, which no person granted, as a
    /// person is asked about it.
    pub(crate) fn asked(&self, missing: &SecretRequest) -> Vec<AskedSecret> {
        missing
            .reads()
            .iter()
            .filter_map(|read| {
                let declared = self
                    .declared
                    .iter()
                    .find(|declared| declared.name.as_str() == read.variable())?;
                Some(AskedSecret {
                    consumer: self.consumer.clone(),
                    variable: read.variable().to_owned(),
                    store: read.store().to_owned(),
                    reference: read.reference().to_owned(),
                    source: declared.source.clone(),
                    // The person reads the path without the `.` of a `cwd`.
                    file: declared.chosen_by.components().collect(),
                    required: matches!(declared.fallback, Fallback::Required),
                })
            })
            .collect()
    }

    /// Reports whether the unit reads a 1Password reference that `allowed`
    /// grants and whose value mxv does not hold.
    pub(crate) fn asks_one_password(&self, allowed: &Allowed) -> bool {
        let to_read = allowed.to_read();
        self.declared.iter().any(|declared| {
            matches!(declared.source, SecretSource::Reference { .. })
                && declared.read().is_some_and(|read| to_read.contains(&read))
        })
    }

    /// Returns the failure of a unit whose starmap file or approvals changed
    /// after its secrets were read and right before its start, for its first
    /// required variable, or else its first one.
    pub(crate) fn changed(&self, manifest: &Manifest) -> Option<SecretFailure> {
        let required = |declared: &&Declared| matches!(declared.fallback, Fallback::Required);
        let first = self.declared.iter().find(required);
        first
            .or_else(|| self.declared.first())
            .map(|declared| self.failure(declared, SecretProblem::Changed, manifest))
    }

    /// Returns the failure of the first required variable of `missing`,
    /// the secrets that no person granted, or `None` when each of them falls
    /// back to a default or may stay unset. The failure names each of
    /// `missing`. `manifest` gives the sign-in.
    pub(crate) fn not_granted(
        &self,
        missing: &[AskedSecret],
        manifest: &Manifest,
    ) -> Option<SecretFailure> {
        self.declared
            .iter()
            .filter(|declared| matches!(declared.fallback, Fallback::Required))
            .find(|declared| {
                missing
                    .iter()
                    .any(|asked| asked.variable == declared.name.as_str())
            })
            .map(|declared| SecretFailure {
                missing: missing.to_vec(),
                ..self.failure(declared, SecretProblem::NotGranted, manifest)
            })
    }

    /// Returns the failure of every required variable that `reason`
    /// keeps from being read, such as a secret grant file that cannot be
    /// read, or `None` when the unit reads no reference.
    pub(crate) fn unreadable(&self, reason: &str, manifest: &Manifest) -> Option<SecretFailure> {
        self.declared
            .iter()
            .filter(|declared| declared.source.reference().is_some())
            .find(|declared| matches!(declared.fallback, Fallback::Required))
            .map(|declared| {
                self.failure(
                    declared,
                    SecretProblem::Unavailable {
                        reason: reason.to_owned(),
                    },
                    manifest,
                )
            })
    }

    /// Returns the failure of `declared` with `problem`.
    pub(super) fn failure(
        &self,
        declared: &Declared,
        problem: SecretProblem,
        manifest: &Manifest,
    ) -> SecretFailure {
        SecretFailure {
            consumer: self.consumer.clone(),
            variable: declared.name.as_str().to_owned(),
            source: declared.source.clone(),
            file: declared.chosen_by.clone(),
            problem,
            sign_in_table: sign_in_table(manifest, declared.name.as_str()),
            keychain: None,
            missing: Vec::new(),
        }
    }

    /// Reads the value of each variable through `resolvers` by the deadline
    /// that `unlock` gives once every source of the host was read, which has
    /// [`SECRET_WAIT`],
    /// for the workspace whose stable id is `id`. A reference that
    /// `allowed` does not grant is never read, and a variable receives a value
    /// only when `allowed` grants that variable with its store and reference. A
    /// value that `allowed` holds is not read again. A
    /// variable whose value cannot be read
    /// takes its default, or stays unset when it is optional, with a
    /// warning that names it; any other fails the unit. `manifest` gives
    /// the sign-in of a failure.
    pub(crate) fn resolve(
        &self,
        id: &WorkspaceId,
        resolvers: &[&dyn Resolver],
        host: &HostReader<'_>,
        allowed: &Allowed,
        unlock: &Unlock,
        manifest: &Manifest,
    ) -> Resolved {
        let (granted, held) = (&allowed.granted, &allowed.held);
        let to_read = allowed.to_read();
        let host_deadline = clock::now() + SECRET_WAIT;
        let mut hosted = sources::read(host, &self.declared, &to_read, host_deadline);
        // The other stores start only now, so a slow `gh` or `aws` takes
        // nothing from the time that a person has to unlock 1Password.
        let deadline = unlock.deadline(clock::now(), self.asks_one_password(allowed));
        let references: BTreeSet<&str> = to_read.iter().map(SecretRead::reference).collect();
        let guards: Vec<Guarded<'_>> = resolvers
            .iter()
            .map(|inner| Guarded {
                inner: *inner,
                allowed: &references,
                unlock,
            })
            .collect();
        let caller = Bindings::new();
        let workspace = keychain_workspace(id);
        let app = keychain_app(self.unit());
        let places = Places::new(self.source.clone()).workspace(
            workspace.clone(),
            app.clone(),
            self.source.clone(),
        );
        let mut context = Context::new(places, &caller, deadline);
        for guard in &guards {
            context = context.resolver(guard);
        }
        let mut resolution = resolve(&self.spec, Mode::Local, &context);
        let mut values = Vec::new();
        let mut notes = self.notes.clone();
        for declared in &self.declared {
            if let Some(value) = held.get(declared.name.as_str()) {
                values.push((declared.name.as_str().to_owned(), value.duplicate()));
                continue;
            }
            let problem = if let Some(read) = hosted.remove(declared.name.as_str()) {
                match read {
                    Ok(secret) => {
                        values.push((declared.name.as_str().to_owned(), secret));
                        continue;
                    }
                    Err(problem) => problem,
                }
            } else if declared.read().is_some_and(|read| !granted.contains(&read)) {
                // Another variable may have the same reference with a grant,
                // so starmap may hold a value for this one.
                SecretProblem::NotGranted
            } else if let Some(Bound::Secret(secret)) = resolution.bindings.get(&declared.name) {
                values.push((declared.name.as_str().to_owned(), secret.duplicate()));
                continue;
            } else {
                let index = resolution
                    .failures
                    .iter()
                    .position(|failure| failure.name == declared.name);
                match index {
                    Some(index) => SecretProblem::Unavailable {
                        reason: describe(
                            &resolution.failures.swap_remove(index).problem,
                            declared,
                            unlock,
                        ),
                    },
                    // An optional variable that no store holds stays
                    // unset, as starmap leaves it.
                    None => continue,
                }
            };
            match &declared.fallback {
                Fallback::Required => {
                    let mut failure = self.failure(declared, problem, manifest);
                    if declared.source == SecretSource::Saved {
                        failure.keychain = Some(KeychainItem {
                            service: format!("starmap.{}", workspace.as_str()),
                            account: format!("{}/{}", app.as_str(), declared.name.as_str()),
                        });
                    }
                    return Resolved::Failed(failure);
                }
                Fallback::Default(default) => {
                    values.push((declared.name.as_str().to_owned(), default.duplicate()));
                    notes.push(self.fell_back(declared, &problem, "started it with the default"));
                }
                Fallback::Optional => {
                    notes.push(self.fell_back(declared, &problem, "left it unset"));
                }
            }
        }
        Resolved::Ready { values, notes }
    }

    /// Returns the warning that `declared` fell back, as `did` says,
    /// because of `problem`.
    fn fell_back(&self, declared: &Declared, problem: &SecretProblem, did: &str) -> ProcessNote {
        let why = problem.why(&declared.source);
        let from = declared.source.described();
        ProcessNote::SecretDefaulted {
            variable: declared.name.as_str().to_owned(),
            message: format!(
                "could not read the secret {} from {from}, because {why}, so mxv {did}",
                declared.name.as_str()
            ),
        }
    }
}

/// What [`UnitSecrets::resolve`] read for one unit.
#[derive(Debug)]
pub(crate) enum Resolved {
    /// The unit starts with these values, and with a warning for each
    /// variable that fell back.
    Ready {
        /// The value of each variable that has one.
        values: Vec<(String, Secret)>,
        /// One warning for each variable that fell back.
        notes: Vec<ProcessNote>,
    },
    /// A required variable has no value, so the unit does not start.
    Failed(SecretFailure),
}

impl UnitSecrets {
    /// Returns the failure `problem` of the first required variable of `reads`,
    /// or else of the first one, for a task whose values must not reach it any
    /// more. `missing` are the secrets whose approval is gone. It always returns
    /// one, also for a read that the unit does not declare, so that no caller can
    /// take a mismatch for an approval.
    pub(crate) fn withdrawn(
        &self,
        reads: &[SecretRead],
        missing: Vec<AskedSecret>,
        problem: SecretProblem,
    ) -> SecretFailure {
        let read = |declared: &&Declared| {
            let name = declared.name.as_str();
            reads.iter().any(|read| read.variable() == name)
        };
        let mut found = self.declared.iter().filter(read).collect::<Vec<_>>();
        found.sort_by_key(|declared| !matches!(declared.fallback, Fallback::Required));
        if let Some(declared) = found.first() {
            // The sign-in of a store repairs no approval, so none is named.
            return SecretFailure {
                missing,
                ..self.failure(declared, problem, &Manifest::default())
            };
        }
        let first = reads.first();
        let text = |part: fn(&SecretRead) -> &str| first.map_or("", part).to_owned();
        SecretFailure {
            consumer: self.consumer.clone(),
            variable: text(SecretRead::variable),
            source: SecretSource::Reference {
                store: text(SecretRead::store),
                reference: text(SecretRead::reference),
            },
            file: self.source.clone(),
            problem,
            sign_in_table: None,
            keychain: None,
            missing,
        }
    }
}

/// What a unit declared and what a person had granted when its secrets were
/// read. It holds no value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadAs {
    /// Each secret or generated variable, where its value comes from, and
    /// whether the unit needs it.
    declared: BTreeMap<String, (SecretSource, bool)>,
    /// The reads of the unit that a person had granted.
    granted: Vec<SecretRead>,
}

impl ReadAs {
    /// Returns what `unit` declares, of which `granted` is granted.
    pub(crate) fn of(unit: &UnitSecrets, granted: &[SecretRead]) -> Self {
        let declared = unit.declared.iter().map(|declared| {
            let required = matches!(declared.fallback, Fallback::Required);
            let name = declared.name.as_str().to_owned();
            (name, (declared.source.clone(), required))
        });
        Self {
            declared: declared.collect(),
            granted: granted.to_vec(),
        }
    }

    /// Reports whether values that were read for this may go to a unit that is
    /// `now`: it declares the same, and no approval is gone.
    pub(crate) fn covers(&self, now: &Self) -> bool {
        self.declared == now.declared && self.granted.iter().all(|read| now.granted.contains(read))
    }

    /// Returns those of `values`, which were read for this, that still hold for
    /// a unit that is `now`: the variable has the same source, and its approval
    /// was there and still is. The credentials of an AWS profile belong
    /// together and expire, so none of them is among the result.
    pub(crate) fn still_held(&self, now: &Self, values: &[(String, Secret)]) -> Held {
        let granted = |variable: &str| {
            let read = |granted: &[SecretRead]| {
                granted
                    .iter()
                    .find(|read| read.variable() == variable)
                    .cloned()
            };
            read(&self.granted) == read(&now.granted)
        };
        let holds = |variable: &str| {
            let (Some((before, _)), Some((source, _))) =
                (self.declared.get(variable), now.declared.get(variable))
            else {
                return false;
            };
            let expires = matches!(source, SecretSource::Host(HostSource::AwsProfile { .. }));
            before == source && !expires && granted(variable)
        };
        values
            .iter()
            .filter(|(variable, _)| holds(variable))
            .map(|(variable, value)| (variable.clone(), value.duplicate()))
            .collect()
    }
}

/// The values of a unit that need no second read, by variable.
pub(crate) type Held = BTreeMap<String, Secret>;

/// What a unit may read, and what mxv holds of it already.
#[derive(Debug, Default)]
pub(crate) struct Allowed {
    /// The reads of the unit that a person granted.
    pub(crate) granted: Vec<SecretRead>,
    /// The values that an earlier read of the command gave and that still hold.
    pub(crate) held: Held,
}

impl Allowed {
    /// Returns the granted reads whose value mxv does not hold.
    pub(super) fn to_read(&self) -> Vec<SecretRead> {
        let missing = |read: &&SecretRead| !self.held.contains_key(read.variable());
        self.granted.iter().filter(missing).cloned().collect()
    }
}

/// What one AWS profile gives a unit now.
struct Profile<'a> {
    /// A source of the profile, whose words name it.
    source: &'a HostSource,
    /// Each variable that reads a field of it, with the field's value, or
    /// `None` when the profile gives none.
    variables: Vec<(&'a str, Option<Secret>)>,
}

/// Replaces in `values`, the values of `unit`, those of each AWS profile with
/// what the profile gives `reader` by `deadline`. The credentials of one
/// profile belong together, so they are replaced only when the profile gives
/// every variable that has a value and no other.
pub(crate) fn renew(
    unit: &UnitSecrets,
    reader: &HostReader<'_>,
    granted: &[SecretRead],
    values: &mut [(String, Secret)],
    deadline: Instant,
) -> Vec<ProcessNote> {
    let mut profiles: BTreeMap<&str, Profile<'_>> = BTreeMap::new();
    for declared in &unit.declared {
        let SecretSource::Host(source @ HostSource::AwsProfile { profile, .. }) = &declared.source
        else {
            continue;
        };
        if declared.read().is_some_and(|read| granted.contains(&read)) {
            let fresh = reader.read(source, deadline).ok();
            let profile = profiles.entry(profile).or_insert_with(|| Profile {
                source,
                variables: Vec::new(),
            });
            profile.variables.push((declared.name.as_str(), fresh));
        }
    }
    let mut notes = Vec::new();
    for Profile { source, variables } in profiles.into_values() {
        let held = |variable: &str| values.iter().any(|(name, _)| name == variable);
        if !variables.iter().any(|(variable, _)| held(variable)) {
            continue;
        }
        if !variables
            .iter()
            .all(|(variable, fresh)| fresh.is_some() == held(variable))
        {
            let described = source.described();
            let sign_in = source.sign_in().unwrap_or_default();
            notes.push(ProcessNote::CredentialsKept {
                profile: source.reads().to_owned(),
                message: format!(
                    "could not read {described} again after the builds, so {} starts with the credentials read before the builds, which may have expired; `{sign_in}` signs in again",
                    unit.unit()
                ),
            });
            continue;
        }
        for (variable, fresh) in variables {
            let held = values.iter_mut().find(|(name, _)| name == variable);
            if let (Some((_, value)), Some(fresh)) = (held, fresh) {
                *value = fresh;
            }
        }
    }
    notes
}

/// A declared task that lists secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSecrets {
    /// The task, as a question and its grant entries name it.
    consumer: TaskConsumer,
    /// The directory that the paths of `task` are relative to.
    root: PathBuf,
    /// The task.
    task: Task,
}

impl TaskSecrets {
    /// Returns the task `name` of `home`, one of the task homes of
    /// `workspace`, or `None` when it lists no secret.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] when phase refuses the name of its entries, which
    /// never happens for a task's name.
    pub fn of(
        workspace: &Workspace,
        home: &TaskHome,
        name: &TaskName,
        task: &Task,
    ) -> Result<Option<Self>, Unrunnable> {
        if task.secrets.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            consumer: TaskConsumer::new(
                name.clone(),
                home.checkout.clone(),
                workspace.has_several_checkouts(),
            )?,
            root: home.root.clone(),
            task: task.clone(),
        }))
    }

    /// Returns each task of `homes`, the task homes of `workspace`, that lists
    /// a secret.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TaskSecrets::of`].
    pub fn declared(workspace: &Workspace, homes: &[TaskHome]) -> Result<Vec<Self>, Unrunnable> {
        let tasks = homes.iter().flat_map(|home| {
            home.tasks
                .iter()
                .map(move |(name, task)| (home, name, task))
        });
        tasks
            .filter_map(|(home, name, task)| Self::of(workspace, home, name, task).transpose())
            .collect()
    }

    /// Returns the task, whose text names it, such as `the task report`.
    #[must_use]
    pub const fn consumer(&self) -> &TaskConsumer {
        &self.consumer
    }

    /// Returns the directory that the task runs in.
    pub(crate) fn directory(&self) -> PathBuf {
        self.root.join(&self.task.dir)
    }

    /// Returns the variables that the task lists.
    pub(crate) fn names(&self) -> &[String] {
        &self.task.secrets
    }

    /// Returns a process that runs where the task runs and has its starmap
    /// file, so that the file is found and checked as a process's is.
    fn as_process(&self) -> Process {
        Process {
            argv: self.task.argv.clone(),
            cwd: self.directory(),
            env: BTreeMap::new(),
            ports: BTreeMap::new(),
            listen: None,
            ready: None,
            depends_on: Vec::new(),
            other_units: Vec::new(),
            oneshot: false,
            needs: Vec::new(),
            build: None,
            gate: true,
            hosts: Vec::new(),
            starmap: self.task.starmap.as_ref().map(|file| self.root.join(file)),
        }
    }
}

/// Returns the secrets that `task` lists, from one read of its starmap file.
pub(crate) fn of_task(inputs: &Inputs<'_>, task: &TaskSecrets) -> Result<UnitSecrets, Unrunnable> {
    let name = task.consumer.name().as_str();
    let task_q = quoted(name);
    let process = task.as_process();
    let of_the_task = |failure: Unrunnable| Unrunnable {
        unit: None,
        message: format!("the secrets of the task {task_q}: {}", failure.message),
        kind: failure.kind,
    };
    let (source, _) = placed(inputs, name, &process).map_err(of_the_task)?;
    let found = provided::spec_of(inputs, name, &process).map_err(of_the_task)?;
    let file = provided::starmap_file(inputs.checkout, &process).0;
    let (relative, shown) = provided::file_shown(&file, &source);
    let refused = |variable: &str, why: &str| Unrunnable {
        kind: UnrunnableKind::TaskSecret {
            variable: variable.to_owned(),
            file: relative.clone(),
        },
        unit: None,
        message: format!(
            "the task {task_q} lists {} in `secrets`, and the starmap file {shown} {why}",
            quoted(variable)
        ),
    };
    let Some((spec, file)) = found else {
        let first = task.names().first().map_or("", String::as_str);
        return Err(refused(first, "does not exist"));
    };
    let tables = sources::tables(inputs, &source);
    let mut declared = Vec::new();
    for variable in task.names() {
        let found = spec
            .variables()
            .find(|(name, _)| name.as_str() == variable.as_str());
        let Some((name, found)) = found else {
            return Err(refused(variable, "does not declare it"));
        };
        if !matches!(found.source(), Source::Secret { .. }) {
            return Err(refused(
                variable,
                "does not declare it with source = \"secret\"",
            ));
        }
        let secret = Declared::of(name, found, &tables, &[], &file);
        let Some(secret) = secret.filter(|secret| secret.source.reference().is_some()) else {
            return Err(refused(variable, "declares it without a reference"));
        };
        declared.push(secret);
    }
    let read_by_starmap: Vec<&str> = declared
        .iter()
        .filter(|declared| !matches!(declared.source, SecretSource::Host(_)))
        .map(|declared| declared.name.as_str())
        .collect();
    let spec = keeping(spec, |variable| read_by_starmap.contains(&variable)).map_err(|reason| {
        Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: None,
            message: format!(
                "mxv cannot read the secrets of the task {task_q} from the starmap file {shown}: {reason}"
            ),
        }
    })?;
    Ok(UnitSecrets {
        consumer: Consumer::Task(Box::new(task.consumer.clone())),
        spec,
        source,
        declared,
        notes: Vec::new(),
    })
}
