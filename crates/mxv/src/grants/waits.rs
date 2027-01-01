//! What one repository waits for: the secrets that its units and tasks ask for
//! and no person granted. A workspace whose own units belong to no repository
//! waits in the same way.

use multiverse::{AskedSecret, Consumer, Error, GrantRepository, Runs, SecretAsk, Workspace};

use crate::failures::MxvFailure;
use crate::run_failures::Unfinished;

/// One repository that waits, with the workspaces that wait on it.
#[derive(Debug)]
pub(crate) struct Waits {
    /// The repository, whose grant the units share.
    repository: GrantRepository,
    /// The secrets that the units and tasks of every listed workspace ask for.
    secrets: SecretAsk,
    /// The workspaces, in name order.
    pub(super) workspaces: Vec<String>,
}

/// A yes to several repositories whose grants stopped at one of them.
#[derive(Debug)]
pub(crate) struct Stopped {
    /// The repositories that were granted all that they wait for.
    pub(super) granted: Vec<String>,
    /// The others, the one whose grant stopped first.
    pub(super) left: Vec<String>,
    /// Why.
    pub(super) error: Error,
}

impl From<Box<Stopped>> for Unfinished {
    fn from(stopped: Box<Stopped>) -> Self {
        Self {
            error: MxvFailure::from(stopped.error),
            granted: stopped.granted,
            left: stopped.left,
        }
    }
}

/// Writes the secret grants of each of `repositories`, one after another, with
/// exactly what they hold, which the question printed.
///
/// # Errors
///
/// Returns the first repository whose grant could not be written. The
/// repositories before it are granted.
pub(crate) fn grant(runs: &Runs, repositories: &[Waits]) -> Result<(), Box<Stopped>> {
    grant_with(repositories, &mut |ask| runs.grant_secrets(ask))
}

/// Passes each secret approval of `repositories` to `write`, as [`grant`]
/// writes them.
///
/// # Errors
///
/// Returns the first one that `write` refuses.
pub(super) fn grant_with(
    repositories: &[Waits],
    write: &mut dyn FnMut(&SecretAsk) -> Result<(), Error>,
) -> Result<(), Box<Stopped>> {
    let names = |waits: &[Waits]| -> Vec<String> {
        let names = waits.iter().map(Waits::repository);
        names.map(str::to_owned).collect()
    };
    for (index, waits) in repositories.iter().enumerate() {
        let (granted, left) = repositories.split_at(index);
        write(&waits.secrets).map_err(|error| {
            Box::new(Stopped {
                granted: names(granted),
                left: names(left),
                error,
            })
        })?;
    }
    Ok(())
}

impl Waits {
    /// Returns what the units and tasks of `workspace` wait for, by repository
    /// in the order of a question.
    pub(crate) fn of(
        workspace: &Workspace,
        secrets: impl IntoIterator<Item = SecretAsk>,
    ) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        for ask in secrets {
            let waits = Self {
                repository: ask.grant_repository().clone(),
                secrets: ask,
                workspaces: vec![workspace.name.to_string()],
            };
            waits.add_to(&mut all);
        }
        all.sort_by(|left, right| left.repository.order().cmp(&right.repository.order()));
        all
    }

    /// Adds `self` to what the same repository waits for in `all`, or beside
    /// them.
    pub(super) fn add_to(self, all: &mut Vec<Self>) {
        let mut listed = all.iter_mut();
        match listed.find(|waits| waits.repository.same_grant(&self.repository)) {
            Some(waits) => waits.merge(self),
            None => all.push(self),
        }
    }

    /// Returns the repository whose grant the units share.
    pub(super) const fn grants(&self) -> &GrantRepository {
        &self.repository
    }

    /// Adds what `other` of the same repository waits for.
    fn merge(&mut self, other: Self) {
        self.secrets.merge(&other.secrets);
        for workspace in other.workspaces {
            if !self.workspaces.contains(&workspace) {
                self.workspaces.push(workspace);
            }
        }
    }

    /// Returns the repository's name, such as `shop`.
    pub(crate) fn repository(&self) -> &str {
        self.repository.repository()
    }

    /// Reports whether the waits are of a workspace's own units and tasks, which
    /// belong to no repository.
    pub(crate) const fn is_workspace(&self) -> bool {
        self.repository.is_workspace()
    }

    /// Returns each secret that the units and tasks ask for, in their start
    /// order.
    pub(crate) fn secrets(&self) -> impl Iterator<Item = &AskedSecret> {
        self.secrets.secrets().iter()
    }

    /// Returns each distinct consumer (unit or task) that a yes writes a secret
    /// approval for, in order, with units before tasks.
    pub(in crate::grants) fn consumers(&self) -> Vec<Consumer> {
        let mut entries: Vec<Consumer> = Vec::new();
        for asked in self.secrets() {
            if !entries
                .iter()
                .any(|entry| entry.same_entry(&asked.consumer))
            {
                entries.push(asked.consumer.clone());
            }
        }
        entries
    }
}
