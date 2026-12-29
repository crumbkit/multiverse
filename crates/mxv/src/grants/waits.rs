//! What one repository waits for: the permissions and the secrets that its
//! units and tasks ask for and no person granted. A workspace whose own units
//! belong to no repository waits in the same way.

use std::path::PathBuf;

use multiverse::phase::Growth;
use multiverse::{
    AskedSecret, Error, GrantRepository, Manifest, Outside, PermissionAsk, Routine, Runs,
    SecretAsk, Workspace,
};

use crate::failures::MxvFailure;
use crate::run_failures::{Partly, Unfinished};

mod entry;

pub(super) use entry::Entry;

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

/// One repository that waits, with the workspaces that wait on it. It holds at
/// least one permission or one secret.
#[derive(Debug)]
pub(crate) struct Waits {
    /// The repository, whose grant the units share.
    repository: GrantRepository,
    /// The permissions that the units of every listed workspace ask for.
    permissions: Option<PermissionAsk>,
    /// The secrets that the units and tasks of every listed workspace ask for.
    secrets: Option<SecretAsk>,
    /// The workspaces, in name order.
    pub(super) workspaces: Vec<String>,
    /// The entries of which a manifest that the command read, or the
    /// permission grant on disk, runs a unit outside the sandbox.
    outside: Outside,
    /// The routine access of the units, which a yes does not write.
    routine: Routine,
}

/// One approval that a yes writes.
pub(super) enum Approval<'a> {
    /// A permission grant.
    Permissions(&'a PermissionAsk),
    /// A secret grant.
    Secrets(&'a SecretAsk),
}

/// A yes to several repositories whose grants stopped at one of them.
#[derive(Debug)]
pub(crate) struct Stopped {
    /// The repositories that were granted all that they wait for.
    pub(super) granted: Vec<String>,
    /// The others, the one whose grant stopped first.
    pub(super) left: Vec<String>,
    /// What was granted of the one whose grant stopped.
    pub(super) first: Partly,
    /// Why.
    pub(super) error: Error,
}

impl From<Box<Stopped>> for Unfinished {
    fn from(stopped: Box<Stopped>) -> Self {
        Self {
            error: MxvFailure::from(stopped.error),
            granted: stopped.granted,
            left: stopped.left,
            first: stopped.first,
        }
    }
}

/// Writes the grants of each of `repositories`, one after another, with exactly
/// what they hold, which the question printed.
///
/// # Errors
///
/// Returns the first repository whose grant could not be written. The
/// repositories before it are granted.
pub(crate) fn grant(runs: &Runs, repositories: &[Waits]) -> Result<(), Box<Stopped>> {
    grant_with(repositories, &mut |approval| match approval {
        Approval::Permissions(ask) => runs.grant(ask),
        Approval::Secrets(ask) => runs.grant_secrets(ask),
    })
}

/// Passes each approval of `repositories` to `write`, as [`grant`] writes them:
/// for each repository the permissions and then the secrets.
///
/// # Errors
///
/// Returns the first one that `write` refuses.
pub(super) fn grant_with(
    repositories: &[Waits],
    write: &mut dyn FnMut(Approval<'_>) -> Result<(), Error>,
) -> Result<(), Box<Stopped>> {
    let names = |waits: &[Waits]| -> Vec<String> {
        let names = waits.iter().map(Waits::repository);
        names.map(str::to_owned).collect()
    };
    for (index, waits) in repositories.iter().enumerate() {
        let (granted, left) = repositories.split_at(index);
        let stopped = |first| {
            move |error| {
                Box::new(Stopped {
                    granted: names(granted),
                    left: names(left),
                    first,
                    error,
                })
            }
        };
        if let Some(ask) = &waits.permissions {
            write(Approval::Permissions(ask)).map_err(stopped(Partly::default()))?;
        }
        if let Some(ask) = &waits.secrets {
            write(Approval::Secrets(ask)).map_err(stopped(Partly {
                permissions: waits.permissions.is_some(),
                secrets: true,
            }))?;
        }
    }
    Ok(())
}

impl Waits {
    /// Returns what the units and tasks of `workspace` wait for, by repository in
    /// the order of a question: `permissions` and `secrets`. `outside` are the
    /// entries of each repository of which the workspace's manifest or the grant
    /// on disk runs a unit outside the sandbox.
    pub(crate) fn of(
        workspace: &Workspace,
        permissions: Vec<PermissionAsk>,
        secrets: impl IntoIterator<Item = SecretAsk>,
        outside: &[(GrantRepository, Outside)],
    ) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        for ask in permissions {
            let mut waits = Self::nothing(workspace, ask.grant_repository());
            waits.permissions = Some(ask);
            waits.add_to(&mut all);
        }
        for ask in secrets {
            let mut waits = Self::nothing(workspace, ask.grant_repository());
            waits.secrets = Some(ask);
            waits.add_to(&mut all);
        }
        for waits in &mut all {
            for (repository, outside) in outside {
                waits.know(repository, outside);
            }
        }
        all.sort_by(|left, right| left.repository.order().cmp(&right.repository.order()));
        all
    }

    /// Returns `repository` of `workspace`, which waits for nothing yet.
    fn nothing(workspace: &Workspace, repository: &GrantRepository) -> Self {
        Self {
            repository: repository.clone(),
            permissions: None,
            secrets: None,
            workspaces: vec![workspace.name.to_string()],
            outside: Outside::default(),
            routine: Routine::default(),
        }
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

    /// Returns what a command that mxv refuses waits for in `workspace`, whose
    /// units `manifest` declares: `permissions`, and the `secrets` of the same
    /// units.
    pub(crate) fn refused(
        runs: &Runs,
        workspace: &Workspace,
        manifest: &Manifest,
        permissions: Vec<PermissionAsk>,
        secrets: Vec<SecretAsk>,
    ) -> Vec<Self> {
        let outside = runs.outside(workspace, workspace.id.as_ref(), manifest);
        Self::of(workspace, permissions, secrets, &outside)
    }

    /// Returns these waits with `routine`, the routine access of the units of
    /// the same repository, less what the waits name themselves.
    #[must_use]
    pub(crate) fn with_routine(mut self, routine: Routine) -> Self {
        self.routine = match &self.permissions {
            Some(ask) => routine.without(ask),
            None => routine,
        };
        self
    }

    /// Returns these waits with the routine access that `routine` gives their
    /// repository, as [`Waits::with_routine`] does.
    pub(crate) fn with_routine_of(self, routine: &[(GrantRepository, Routine)]) -> Self {
        let mut listed = routine.iter();
        match listed.find(|(repository, _)| repository.same_grant(&self.repository)) {
            Some((_, routine)) => self.with_routine(routine.clone()),
            None => self,
        }
    }

    /// Returns the routine access of the units.
    pub(super) const fn routine(&self) -> &Routine {
        &self.routine
    }

    /// Returns the repository whose grant the units share.
    pub(super) const fn grants(&self) -> &GrantRepository {
        &self.repository
    }

    /// Adds the entries `outside` of a workspace that the command read, when it
    /// contains the same repository. The workspace may wait for nothing itself.
    pub(super) fn know(&mut self, repository: &GrantRepository, outside: &Outside) {
        if self.repository.same_grant(repository) {
            self.outside.extend(outside.clone());
        }
    }

    /// Adds what `other` of the same repository waits for.
    fn merge(&mut self, other: Self) {
        match (&mut self.permissions, other.permissions) {
            (Some(mine), Some(theirs)) => {
                mine.merge(&theirs);
            }
            (mine @ None, theirs) => *mine = theirs,
            (Some(_), None) => {}
        }
        match (&mut self.secrets, other.secrets) {
            (Some(mine), Some(theirs)) => {
                mine.merge(&theirs);
            }
            (mine @ None, theirs) => *mine = theirs,
            (Some(_), None) => {}
        }
        for workspace in other.workspaces {
            if !self.workspaces.contains(&workspace) {
                self.workspaces.push(workspace);
            }
        }
        self.outside.extend(other.outside);
    }

    /// Returns the repository's name, such as `shop`.
    pub(crate) fn repository(&self) -> &str {
        self.repository.repository()
    }

    /// Returns the source directory of the repository, or the stable id of a
    /// workspace.
    pub(crate) fn paths(&self) -> &[PathBuf] {
        self.repository.paths()
    }

    /// Reports whether the waits are of a workspace's own units and tasks, which
    /// belong to no repository.
    pub(crate) const fn is_workspace(&self) -> bool {
        self.repository.is_workspace()
    }

    /// Returns the repository's name in quotation marks, told apart from another
    /// one of `all` with the same name.
    pub(crate) fn named_among(&self, all: &[Self]) -> String {
        super::named_apart(&self.repository, all.iter().map(Self::grants))
    }

    /// Returns the permissions that the units ask for.
    pub(crate) const fn permissions(&self) -> Option<&PermissionAsk> {
        self.permissions.as_ref()
    }

    /// Returns what each unit asks for beyond its permission grant.
    pub(super) fn growth(&self) -> Option<&Growth> {
        self.permissions.as_ref().map(PermissionAsk::growth)
    }

    /// Returns one sentence for each unit that asks for a permission.
    pub(crate) fn sentences(&self) -> Vec<String> {
        self.growth().map(Growth::sentences).unwrap_or_default()
    }

    /// Returns each secret that the units ask for, in their start order.
    pub(crate) fn secrets(&self) -> impl Iterator<Item = &AskedSecret> {
        self.secrets.iter().flat_map(SecretAsk::secrets)
    }

    /// Reports whether a unit that the approval of `asked` covers runs outside
    /// the sandbox, as [`Waits::runs_outside`] says. A task always does.
    pub(super) fn reads_outside(&self, asked: &AskedSecret) -> bool {
        asked
            .consumer
            .unit()
            .is_none_or(|unit| self.runs_outside(unit))
    }

    /// Reports whether any unit that mxv knows of and that the entry of `unit`
    /// covers runs outside the sandbox: in a manifest that the
    /// command read, by the permissions that this list holds, or by the
    /// permission grant on disk. Each place that prints the mark reads it here.
    fn runs_outside(&self, unit: &str) -> bool {
        self.outside.covers(unit) || self.leaves(unit)
    }

    /// Reports whether a yes to this list lets the unit of the entry of `unit`
    /// run outside the sandbox.
    fn leaves(&self, unit: &str) -> bool {
        let asked = self.permissions.iter().flat_map(PermissionAsk::units);
        let mut asked = asked.filter(|asked| asked.outside);
        asked.any(|asked| asked.unit == unit)
    }

    /// Returns what the units ask for.
    pub(super) const fn asked(&self) -> Asked {
        match (&self.permissions, &self.secrets) {
            (Some(_), None) => Asked::Permissions,
            (Some(_), Some(_)) => Asked::Both,
            (None, _) => Asked::Secrets,
        }
    }
}
