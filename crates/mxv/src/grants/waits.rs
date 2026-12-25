//! What one set of repositories waits for: the permissions and the secrets
//! that its units and tasks ask for and no person granted.

use std::path::PathBuf;

use multiverse::phase::{GrantPlace, Growth, WorkspaceId};
use multiverse::{
    AskedSecret, Consumer, Error, GrantRepository, Outside, PermissionAsk, Runs, SecretAsk,
    Workspace, in_quotes,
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
    /// The entries of which a manifest that the command read, or the
    /// permission grant on disk, runs a unit outside the sandbox.
    outside: Outside,
}

/// One grant entry that a yes writes, as the last lines of a question name it.
#[derive(Debug)]
pub(super) struct Entry {
    /// The unit or the task.
    pub(super) consumer: Consumer,
    /// The file that the entry names.
    from: Option<GrantPlace>,
    /// Whether a unit that it covers runs outside the sandbox, as every task
    /// does.
    pub(super) outside: bool,
    /// Whether the yes itself lets it leave the sandbox.
    pub(super) leaves: bool,
    /// The number of its secrets.
    pub(super) secrets: usize,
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

/// Adds `ask` to `asks`, each read of which stands in one of them: to the first
/// one that takes it, or beside them.
fn add(asks: &mut Vec<SecretAsk>, ask: SecretAsk) {
    let mut held = asks.iter_mut();
    let left = held.try_fold(ask, |ask, mine| mine.take_held(ask));
    let Some(ask) = left else {
        return;
    };
    if !asks.iter_mut().any(|mine| mine.merge(&ask)) {
        asks.push(ask);
    }
}

impl Waits {
    /// Returns what the units of `workspace`, whose stable id is `id`, wait
    /// for: `permissions` and `secrets`, or `None` when there are none. `outside` are
    /// the entries of which the workspace's manifest or the grant on disk runs a
    /// unit outside the sandbox.
    pub(crate) fn new(
        workspace: &Workspace,
        id: &WorkspaceId,
        outside: Outside,
        permissions: Option<PermissionAsk>,
        secrets: impl IntoIterator<Item = SecretAsk>,
    ) -> Option<Self> {
        let mut asks = Vec::new();
        for ask in secrets {
            add(&mut asks, ask);
        }
        if permissions.is_none() && asks.is_empty() {
            return None;
        }
        Some(Self {
            repository: GrantRepository::with_id(workspace, id),
            permissions,
            secrets: asks,
            workspaces: vec![workspace.name.to_string()],
            outside,
        })
    }

    /// Adds the entries `outside` of a workspace that the command read, when it
    /// is of the same repositories. The workspace may wait for nothing itself.
    pub(super) fn know(&mut self, repository: &GrantRepository, outside: &Outside) {
        if self.repository.same_grant(repository) {
            self.outside.extend(outside.clone());
        }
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
            add(&mut self.secrets, ask);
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

    /// Reports whether a unit that the approval of `asked` covers runs outside
    /// the sandbox, as [`Waits::runs_outside`] says. A task always does.
    pub(super) fn reads_outside(&self, asked: &AskedSecret) -> bool {
        match asked.consumer.unit() {
            Some(unit) => self.runs_outside(unit, asked.from.as_ref()),
            None => true,
        }
    }

    /// Reports whether any unit that mxv knows of and that the entry of `unit`
    /// and `from` covers runs outside the sandbox: in a manifest that the
    /// command read, by the permissions that this list holds, or by the
    /// permission grant on disk. Each place that prints the mark reads it here.
    fn runs_outside(&self, unit: &str, from: Option<&GrantPlace>) -> bool {
        self.outside.covers(unit, from) || self.leaves(unit, from)
    }

    /// Reports whether a yes to this list lets the unit of the entry of `unit`
    /// and `from` run outside the sandbox.
    fn leaves(&self, unit: &str, from: Option<&GrantPlace>) -> bool {
        let asked = self.permissions.iter().flat_map(PermissionAsk::units);
        let mut asked = asked.filter(|asked| asked.outside);
        asked.any(|asked| asked.unit == unit && asked.from.as_ref() == from)
    }

    /// Returns each entry that a yes writes a permission or a secret for, the
    /// permissions first.
    pub(super) fn units(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::new();
        let asked = self.permissions.iter().flat_map(PermissionAsk::units);
        for asked in asked {
            entries.push(self.entry(Consumer::Unit(asked.unit), asked.from));
        }
        for asked in self.secrets() {
            let mut listed = entries.iter_mut();
            let same =
                |entry: &&mut Entry| entry.consumer == asked.consumer && entry.from == asked.from;
            if let Some(entry) = listed.find(same) {
                entry.secrets = entry.secrets.saturating_add(1);
            } else {
                let mut entry = self.entry(asked.consumer.clone(), asked.from.clone());
                entry.secrets = 1;
                entries.push(entry);
            }
        }
        entries
    }

    /// Returns the entry of `consumer` and `from`, with no secret counted.
    fn entry(&self, consumer: Consumer, from: Option<GrantPlace>) -> Entry {
        let unit = consumer.unit();
        Entry {
            outside: unit.is_none_or(|unit| self.runs_outside(unit, from.as_ref())),
            leaves: unit.is_some_and(|unit| self.leaves(unit, from.as_ref())),
            consumer,
            from,
            secrets: 0,
        }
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
