//! What one set of repositories waits for: the permissions and the secrets
//! that its units ask for and no person granted.

use std::collections::BTreeSet;
use std::path::PathBuf;

use multiverse::phase::{GrantPlace, Growth, WorkspaceId};
use multiverse::{
    AskedSecret, Error, GrantRepository, Manifest, PermissionAsk, Runs, SecretAsk, Unit, Workspace,
    in_quotes,
};

use super::entries::reads;
use crate::failures::shown;
use crate::run_failures::Partly;

/// The kinds of approval that a list or a question holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// Permissions alone.
    Permissions,
    /// Secrets alone.
    Secrets,
    /// Both.
    Both,
}

impl Asked {
    /// Returns the kinds of `waits` together, or `None` when it is empty.
    pub(super) fn of<'a>(waits: impl IntoIterator<Item = &'a Waits>) -> Option<Self> {
        let kinds = waits.into_iter().map(Waits::asked);
        kinds.reduce(|one, other| if one == other { one } else { Self::Both })
    }

    /// Returns the words that name the kinds, such as `permissions and
    /// secrets`.
    pub(crate) const fn words(self) -> &'static str {
        match self {
            Self::Permissions => "permissions",
            Self::Secrets => "secrets",
            Self::Both => "permissions and secrets",
        }
    }
}

/// One set of repositories that waits, with the workspaces that wait on it.
/// It holds at least one permission or one secret.
#[derive(Debug)]
pub(crate) struct Waits {
    /// The repositories, whose grants the units share.
    repository: GrantRepository,
    /// The permissions that the units of every listed workspace ask for.
    permissions: Option<PermissionAsk>,
    /// The secrets that they ask for. An ask that names a unit from another
    /// checkout than the same unit here stands beside it, because one request
    /// names one checkout. Each read stands in one of them.
    secrets: Vec<SecretAsk>,
    /// The workspaces, in name order.
    pub(super) workspaces: Vec<String>,
    /// The units that ask for a secret and that the manifest of one of the
    /// workspaces runs outside the sandbox, each with the file that declares it.
    outside: BTreeSet<(String, Option<GrantPlace>)>,
}

/// One approval that a yes writes.
pub(super) enum Approval<'a> {
    /// A permission grant.
    Permissions(&'a PermissionAsk),
    /// A secret grant.
    Secrets(&'a SecretAsk),
}

/// The grant that [`Waits::grant`] could not write.
#[derive(Debug)]
pub(crate) struct Unwritten {
    /// What was granted before it, and what is left.
    pub(crate) first: Box<Partly>,
    /// Why.
    pub(crate) error: Error,
}

impl Waits {
    /// Returns what the units of `manifest`, which `workspace` with the stable
    /// id `id` reads, wait for: `permissions` and `secrets`, or `None` when
    /// both are.
    pub(crate) fn new(
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        permissions: Option<PermissionAsk>,
        secrets: Option<SecretAsk>,
    ) -> Option<Self> {
        if permissions.is_none() && secrets.is_none() {
            return None;
        }
        let readers = secrets.iter().flat_map(SecretAsk::secrets);
        let outside = readers.filter(|asked| {
            // A unit whose permissions a person granted before still says that
            // it runs outside the sandbox when it asks for a secret.
            matches!(manifest.unit(&asked.unit), Some(Unit::Process(process)) if process.permissions.is_none())
        });
        let outside = outside
            .map(|asked| (asked.unit.clone(), asked.from.clone()))
            .collect();
        Some(Self {
            repository: GrantRepository::with_id(workspace, id),
            permissions,
            secrets: secrets.into_iter().collect(),
            workspaces: vec![workspace.name.to_string()],
            outside,
        })
    }

    /// Adds what `other` waits for when it is of the same repositories, and
    /// returns `other` when it is not.
    pub(super) fn merge(&mut self, other: Self) -> Option<Self> {
        if !self.repository.same_grant(&other.repository) {
            return Some(other);
        }
        match (&mut self.permissions, other.permissions) {
            (Some(mine), Some(theirs)) => {
                mine.merge(&theirs);
            }
            (mine @ None, theirs) => *mine = theirs,
            (Some(_), None) => {}
        }
        for ask in other.secrets {
            let mut held = self.secrets.iter_mut();
            let left = held.try_fold(ask, |ask, mine| mine.take_held(ask));
            let Some(ask) = left else {
                continue;
            };
            if !self.secrets.iter_mut().any(|mine| mine.merge(&ask)) {
                self.secrets.push(ask);
            }
        }
        self.workspaces.extend(other.workspaces);
        self.outside.extend(other.outside);
        None
    }

    /// Returns the repositories' name, such as `shop+billing`.
    pub(crate) fn repository(&self) -> &str {
        self.repository.repository()
    }

    /// Returns the source directories of the repositories, sorted.
    pub(super) fn paths(&self) -> &[PathBuf] {
        self.repository.paths()
    }

    /// Returns the permissions that the units ask for.
    pub(crate) const fn permissions(&self) -> Option<&PermissionAsk> {
        self.permissions.as_ref()
    }

    /// Returns what each unit asks for beyond its permission grant.
    pub(super) fn growth(&self) -> Option<&Growth> {
        self.permissions.as_ref().map(PermissionAsk::growth)
    }

    /// Returns each secret that the units ask for, in their start order.
    pub(super) fn secrets(&self) -> impl Iterator<Item = &AskedSecret> {
        self.secrets.iter().flat_map(SecretAsk::secrets)
    }

    /// Reports whether a unit that the approval of `asked` covers would run
    /// outside the sandbox: by the permissions that this list holds for the
    /// unit of the same file, or by the manifest that asks for the secret. An
    /// approval that names no file covers each unit of the name.
    pub(super) fn reads_outside(&self, asked: &AskedSecret) -> bool {
        let mut grows = self.growth().into_iter().flat_map(|growth| {
            let outside = growth.unsandboxed_apps();
            outside.map(|app| (app.as_str(), growth.place(app)))
        });
        grows.any(|(app, place)| {
            app == asked.unit && (asked.from.is_none() || place == asked.from.as_ref())
        }) || self
            .outside
            .contains(&(asked.unit.clone(), asked.from.clone()))
    }

    /// Reports whether the permissions that this list holds let `unit` run
    /// outside the sandbox.
    fn grows_outside(&self, unit: &str) -> bool {
        let growth = self.growth().into_iter();
        let mut outside = growth.flat_map(Growth::unsandboxed_apps);
        outside.any(|app| app.as_str() == unit)
    }

    /// Returns each unit that asks for a permission or a secret, with whether
    /// it would run outside the sandbox and the number of its secrets. A name
    /// stands twice when two files declare a unit of it and only one of the
    /// two units runs outside the sandbox.
    pub(super) fn units(&self) -> Vec<(String, bool, usize)> {
        let growth = self.growth().into_iter().flat_map(Growth::apps);
        let mut units: Vec<(String, bool, usize)> = growth
            .map(|(app, _)| (app.to_string(), self.grows_outside(app.as_str()), 0))
            .collect();
        for asked in self.secrets() {
            let outside = self.reads_outside(asked);
            let same = |(unit, out, _): &&mut (String, bool, usize)| {
                *unit == asked.unit && *out == outside
            };
            match units.iter_mut().find(same) {
                Some((_, _, secrets)) => *secrets = secrets.saturating_add(1),
                None => units.push((asked.unit.clone(), outside, 1)),
            }
        }
        units
    }

    /// Returns what the units ask for.
    pub(super) const fn asked(&self) -> Asked {
        match (&self.permissions, self.secrets.is_empty()) {
            (Some(_), true) => Asked::Permissions,
            (Some(_), false) => Asked::Both,
            (None, _) => Asked::Secrets,
        }
    }

    /// Writes the permission grant and then the secret grant of the
    /// repositories, with exactly what they hold, which the question printed.
    ///
    /// # Errors
    ///
    /// Returns the first grant that could not be written. The grants before
    /// it are written.
    pub(crate) fn grant(&self, runs: &Runs) -> Result<(), Unwritten> {
        self.grant_with(&mut |approval| match approval {
            Approval::Permissions(ask) => runs.grant(ask),
            Approval::Secrets(ask) => runs.grant_secrets(ask),
        })
    }

    /// Passes each approval to `write`, as [`Waits::grant`] writes them.
    ///
    /// # Errors
    ///
    /// Returns the first one that `write` refuses.
    pub(super) fn grant_with(
        &self,
        write: &mut dyn FnMut(Approval<'_>) -> Result<(), Error>,
    ) -> Result<(), Unwritten> {
        let mut written: usize = 0;
        if let Some(ask) = &self.permissions {
            write(Approval::Permissions(ask)).map_err(|error| Unwritten {
                first: Box::default(),
                error,
            })?;
        }
        for ask in &self.secrets {
            write(Approval::Secrets(ask)).map_err(|error| Unwritten {
                first: Box::new(self.partly(written)),
                error,
            })?;
            written = written.saturating_add(ask.secrets().len());
        }
        Ok(())
    }

    /// Returns what was granted once the permissions and the first `written`
    /// secrets were, and what is left.
    fn partly(&self, written: usize) -> Partly {
        let mut granted = Vec::new();
        let mut left = Vec::new();
        for (index, asked) in self.secrets().enumerate() {
            // Two units of one name can read one variable, each from a file of
            // its own, and only the file then tells them apart.
            let words = self.reads_words(asked);
            let same = self.secrets().filter(|one| self.reads_words(one) == words);
            let words = if same.count() > 1 {
                format!("{words}, as {} says", in_quotes(&shown(&asked.file)))
            } else {
                words
            };
            if index < written {
                granted.push((words, self.reads_outside(asked)));
            } else {
                left.push((words, self.reads_outside(asked)));
            }
        }
        Partly {
            permissions: self.permissions.is_some(),
            granted,
            left,
        }
    }

    /// Returns the unit and the variable of `asked`, as the line of the
    /// question names them, without the reference.
    fn reads_words(&self, asked: &AskedSecret) -> String {
        let outside = self.reads_outside(asked);
        format!("{} {}", reads(asked, outside), asked.variable)
    }
}
