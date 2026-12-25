//! The secrets of one unit or task: what a person is asked to grant, what fails
//! when no one did, and the values once they are read.

use std::collections::BTreeSet;
use std::path::PathBuf;

use phase::{GrantPlace, SecretRead, SecretRequest, WorkspaceId};
use starmap::{Bindings, Bound, Mode, Secret, Spec};
use starmap_resolve::{Context, Places, Resolver, resolve};

use super::declared::{Declared, Fallback};
use super::problem::{describe, sign_in_table};
use super::stores::{Guarded, keychain_app, keychain_workspace};
use super::{
    Allowed, Consumer, HostReader, KeychainItem, SECRET_WAIT, SecretFailure, SecretProblem,
    SecretSource, Unlock, sources,
};
use crate::clock;
use crate::manifest::Manifest;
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
    /// The checkout or the workspace manifest that declares it, as its
    /// grant entry names it, or `None` when the entry names none, as in a set
    /// of one checkout, or when no file is known to declare it.
    pub from: Option<GrantPlace>,
}

impl AskedSecret {
    /// Reports whether `other`, an ask of the same repositories, needs the same
    /// approval: it reads the same reference from the same store into the same
    /// variable of a unit or a task of the same name, whose grant entry names the same
    /// file.
    #[must_use]
    pub fn same_read(&self, other: &Self) -> bool {
        self.consumer == other.consumer
            && self.variable == other.variable
            && self.store == other.store
            && self.reference == other.reference
            && self.from == other.from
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
                    from: missing.place().cloned(),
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
