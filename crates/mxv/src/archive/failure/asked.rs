//! The command that archive, restore or removal of an archive refused: what
//! the caller gave to it, and the records that decide the next step. The
//! step of a refusal repeats what the caller gave, and every condition here
//! is the library's own, so a step that mxv prints is one that mxv takes.

use std::path::{Path, PathBuf};

use crumbkit::{Call, Then, Yes};
use multiverse::health::{self, Rebuilt};
use multiverse::{
    Archive, ArchivePlanned, ArchiveRecords, ArchiveRefusal, ArchiveState, Checkout, Records,
    RestoreRefusal, UnusableReason, Workspace, WorkspaceName, in_quotes,
};

use super::super::{ArchiveArgs, RestoreArgs, archives};
use super::{ArchiveFailure, Finisher, Holder, Occupant, PinHolder, Repair};
use crate::cli::RemoveArgs;
use crate::command::git_in;
use crate::environment::Environment;
use crate::failures::{MxvFailure, add};
use crate::question::seen;
use crate::verbs::configured;

#[cfg(test)]
pub(crate) mod tests;

/// The flags that the caller gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one flag of the command line"
)]
pub(crate) struct Given {
    /// `--force`.
    pub(super) force: bool,
    /// `--from-origin`.
    pub(super) from_origin: bool,
    /// `--delete-volumes`.
    pub(super) delete_volumes: bool,
    /// `--yes`.
    pub(super) yes: bool,
    /// `--dry-run`.
    pub(super) dry_run: bool,
}

impl Given {
    /// Returns every flag, with `--dry-run` when `dry_run`.
    #[cfg(test)]
    pub(crate) const fn all(dry_run: bool) -> Self {
        Self::of_bits(if dry_run { 31 } else { 15 })
    }

    /// Returns `mxv` with `words` and these flags.
    #[cfg(test)]
    pub(crate) fn call_for_test(self, words: &[&str]) -> Call {
        self.call(words)
    }

    /// Returns these flags without those that `verb` does not take: `archive`,
    /// `restore` or `remove`.
    #[cfg(test)]
    pub(crate) fn for_verb(self, verb: &str) -> Self {
        Self {
            force: self.force && verb != "remove",
            from_origin: self.from_origin && verb == "restore",
            delete_volumes: self.delete_volumes && verb != "restore",
            ..self
        }
    }

    /// Returns the flags whose bits are set in `bits`, `--dry-run` the last
    /// of the five.
    #[cfg(test)]
    pub(crate) const fn of_bits(bits: u8) -> Self {
        Self {
            force: bits & 1 != 0,
            from_origin: bits & 2 != 0,
            delete_volumes: bits & 4 != 0,
            yes: bits & 8 != 0,
            dry_run: bits & 16 != 0,
        }
    }

    /// Returns the flags of `args`, in a run that is a dry run when
    /// `dry_run`. A caller of `mxv sweep` or `mxv clean` gave none of the
    /// flags with which those archive a workspace.
    pub(crate) fn archive(args: &ArchiveArgs, dry_run: bool) -> Self {
        if args.unattended {
            return Self::default();
        }
        Self {
            force: args.force,
            from_origin: false,
            delete_volumes: args.delete_volumes,
            yes: args.yes != Yes::default(),
            dry_run,
        }
    }

    /// Returns the flags of `args`, in a run that is a dry run when
    /// `dry_run`.
    pub(crate) fn restore(args: &RestoreArgs, dry_run: bool) -> Self {
        Self {
            force: args.force,
            from_origin: args.from_origin,
            delete_volumes: false,
            yes: args.yes != Yes::default(),
            dry_run,
        }
    }

    /// Returns the flags of `args`, a removal of an archive, in a run that
    /// is a dry run when `dry_run`.
    pub(crate) fn remove(args: &RemoveArgs, dry_run: bool) -> Self {
        Self {
            force: false,
            from_origin: false,
            delete_volumes: args.delete_volumes,
            yes: args.yes != Yes::default(),
            dry_run,
        }
    }

    /// Reports whether the refused command itself can lose work: it leaves
    /// out what an archive or a restore cannot keep, or deletes docker
    /// volumes. A dry run loses nothing.
    pub(crate) const fn loses(self) -> bool {
        (self.force || self.from_origin || self.delete_volumes) && !self.dry_run
    }

    /// Returns these flags for a dry run, which asks nothing.
    pub(super) const fn checking(self) -> Self {
        Self {
            yes: false,
            dry_run: true,
            ..self
        }
    }

    /// Returns `mxv` with `words` and these flags, for a step that can lose
    /// work. A person runs it in a terminal and answers its question, because
    /// the caller's `--yes` answered another one. After a dry run it is a dry
    /// run too, which loses nothing.
    pub(super) fn lossy(self, words: &[&str]) -> Then {
        let call = Self { yes: false, ..self }.call(words);
        if self.dry_run {
            Then::Run(call)
        } else {
            Then::Terminal(call)
        }
    }

    /// Returns `words` with these flags after them, without `--yes`.
    pub(crate) fn words(self, words: &[&str]) -> Vec<String> {
        Self { yes: false, ..self }.typed(words)
    }

    /// Returns `mxv` with `words` and these flags.
    pub(super) fn call(self, words: &[&str]) -> Call {
        Call::typed(self.typed(words))
    }

    /// Returns `words` with these flags after them.
    fn typed(self, words: &[&str]) -> Vec<String> {
        let flags = [
            (self.force, "--force"),
            (self.from_origin, "--from-origin"),
            (self.delete_volumes, "--delete-volumes"),
            (self.yes, "--yes"),
            (self.dry_run, "--dry-run"),
        ];
        let flags = flags.iter().filter(|(given, _)| *given);
        let words = words.iter().chain(flags.map(|(_, flag)| flag));
        words.map(|word| (*word).to_owned()).collect()
    }
}

/// A command about the archive of a name, which mxv refuses.
pub(crate) struct Asked<'a> {
    /// The environment of the run.
    environment: &'a Environment,
    /// The name of the workspace or the archive.
    name: &'a WorkspaceName,
    /// What the caller gave.
    given: Given,
}

impl<'a> Asked<'a> {
    /// Returns the command about `name` with the flags `given`.
    pub(crate) const fn new(
        environment: &'a Environment,
        name: &'a WorkspaceName,
        given: Given,
    ) -> Self {
        Self {
            environment,
            name,
            given,
        }
    }

    /// Returns the environment of the run.
    pub(crate) const fn environment(&self) -> &'a Environment {
        self.environment
    }

    /// Returns the flags that the caller gave.
    pub(crate) const fn given(&self) -> Given {
        self.given
    }

    /// Returns the name that the command is about.
    pub(crate) const fn name(&self) -> &'a WorkspaceName {
        self.name
    }

    /// Returns `planned`, the plan of the archive that `args` describe, or
    /// the error of the refusal that the archive makes before it asks
    /// anything: the plan's own refusal, or, without `--force`, a path that
    /// only a repository's own `mxv.toml` declares disposable when `--yes`
    /// answers the question or nothing asks it. `mxv archive` and the plan
    /// of the archive pass of `mxv clean` both call it, so the dry run of
    /// `mxv clean` refuses what its real run refuses.
    pub(crate) fn admitted(
        &self,
        planned: ArchivePlanned,
        args: &ArchiveArgs,
    ) -> Result<ArchivePlanned, crumbkit::Error> {
        let answered = args.yes != Yes::default() || args.unattended;
        match planned {
            ArchivePlanned::Refused(refusal) => Err(self.refused(refusal)),
            ArchivePlanned::Ready(plan)
                if !args.force && answered && !plan.removal.manifest.is_empty() =>
            {
                Err(ArchiveFailure::ManifestDisposable {
                    name: self.name.to_string(),
                    paths: plan.removal.manifest.clone(),
                    given: self.given,
                }
                .into())
            }
            planned @ (ArchivePlanned::Ready(_)
            | ArchivePlanned::Finish(_)
            | ArchivePlanned::Unchanged(_)) => Ok(planned),
        }
    }

    /// Returns the error of `refusal`: the failure of a workspace that
    /// `mxv new` did not finish, which every verb that needs a finished
    /// workspace shares, or else the archive's own.
    pub(crate) fn refused(&self, refusal: ArchiveRefusal) -> crumbkit::Error {
        if matches!(refusal, ArchiveRefusal::Creating) {
            let name = self.name.to_string();
            return MxvFailure::Creating { name }.into();
        }
        self.archive_refusal(refusal).into()
    }

    /// Returns the failure of `refusal`.
    fn archive_refusal(&self, refusal: ArchiveRefusal) -> ArchiveFailure {
        let name = self.name.to_string();
        let given = self.given;
        match refusal {
            ArchiveRefusal::NameTaken(archive) => ArchiveFailure::NameTaken {
                name,
                holder: holder(&archive, self.live().as_ref()),
            },
            ArchiveRefusal::PinsGone(archive) => ArchiveFailure::PinsGone {
                name,
                lost: lost(&archive),
                given,
            },
            ArchiveRefusal::WorkspaceRemoved(_) => ArchiveFailure::WorkspaceRemoved { name },
            ArchiveRefusal::RenameUnfinished(other) => ArchiveFailure::RenameUnfinished {
                name,
                other: other.name.to_string(),
            },
            ArchiveRefusal::MirrorMissing { folder, mirror } => ArchiveFailure::MirrorMissing {
                repo: self.repo_of_mirror(&folder),
                folder,
                mirror: mirror.display().to_string(),
                name,
                given,
            },
            ArchiveRefusal::Unusable { folder, reason } => ArchiveFailure::Unusable {
                name,
                repairs: self.repairs(&folder, &reason),
                folder,
                reason: reason.to_string(),
                given,
            },
            ArchiveRefusal::Unkeepable(found) => ArchiveFailure::Unkeepable {
                name,
                items: found.items,
                manifest: found.manifest,
                given,
            },
            ArchiveRefusal::SourceChanged {
                folder,
                differences,
            } => ArchiveFailure::SourceChanged {
                name,
                folder,
                differences,
                given,
            },
            ArchiveRefusal::RecordTooLarge { bytes, most } => ArchiveFailure::RecordTooLarge {
                name,
                bytes,
                most,
                given,
            },
            ArchiveRefusal::NotFound | ArchiveRefusal::Creating => {
                ArchiveFailure::NotFound { name }
            }
            _ => ArchiveFailure::NotFound { name },
        }
    }

    /// Returns the failure of a restore whose records changed after its
    /// question.
    pub(crate) fn restore_changed(&self) -> crumbkit::Error {
        MxvFailure::RestoreChanged {
            name: self.name.to_string(),
            given: self.given,
        }
        .into()
    }

    /// Returns the failure of a restore that `error` ends. The archive names
    /// the repository of a worktree, so the caller cannot give another.
    pub(crate) fn restore_error(&self, error: multiverse::Error) -> crumbkit::Error {
        if let multiverse::Error::RepositoryNotFound { path } = error {
            return ArchiveFailure::RepositoryGone {
                name: self.name.to_string(),
                path,
                given: self.given,
            }
            .into();
        }
        MxvFailure::from(error).into()
    }

    /// Returns the failure of a restore that ends with `refusal`.
    pub(crate) fn restore_refusal(&self, refusal: RestoreRefusal) -> ArchiveFailure {
        let name = self.name.to_string();
        let given = self.given;
        match refusal {
            RestoreRefusal::MirrorMissing { checkouts } => ArchiveFailure::RestoreMirrorMissing {
                name,
                checkouts,
                given,
            },
            RestoreRefusal::Unfinished(_) => ArchiveFailure::RestoreUnfinished {
                name,
                finisher: self.finisher(),
                lost: self.lost(),
            },
            RestoreRefusal::NameTaken { path, record } => ArchiveFailure::RestoreNameTaken {
                name,
                path: path.display().to_string(),
                given,
                occupant: if record {
                    self.occupant()
                } else {
                    Occupant::Directory
                },
            },
            RestoreRefusal::BranchMoved {
                folder,
                branch,
                pinned,
                tip,
            } => ArchiveFailure::BranchMoved {
                name,
                repository: match self.pin_holder(&folder) {
                    PinHolder::Repository(dir) | PinHolder::Mirror(dir) => dir,
                },
                folder,
                branch,
                pinned,
                tip,
                given,
            },
            RestoreRefusal::CommitMissing { folder, commit } => ArchiveFailure::CommitMissing {
                name,
                holder: self.pin_holder(&folder),
                folder,
                commit,
                given,
            },
            RestoreRefusal::RootFileChanged { path } => ArchiveFailure::RootFileChanged {
                name,
                copy: self.copy_of(&path),
                path,
                given,
            },
            RestoreRefusal::IgnoredDamaged { paths } => ArchiveFailure::IgnoredDamaged {
                name,
                paths,
                given,
                tar: self.tar(),
            },
            RestoreRefusal::IgnoredTaken { paths } => {
                ArchiveFailure::IgnoredTaken { name, paths, given }
            }
            RestoreRefusal::HostHookMissing { owner } => ArchiveFailure::HostHookMissing {
                name,
                owner: owner.map_or_else(|| "unknown".to_owned(), |owner| owner.to_string()),
            },
            RestoreRefusal::OriginRefused { folder, refusal } => ArchiveFailure::OriginRefused {
                name,
                folder,
                refusal,
                record: self
                    .environment
                    .archives()
                    .unwrap_or_default()
                    .join(self.name.as_str())
                    .join("archive.json"),
                given,
            },
            RestoreRefusal::NotFound
            | RestoreRefusal::HostFilesDamaged { .. }
            | RestoreRefusal::HostCheckFailed { .. } => ArchiveFailure::RestoreNotFound { name },
            _ => ArchiveFailure::RestoreNotFound { name },
        }
    }

    /// Returns each repository and mirror that held a pin of the archive and
    /// is not there.
    pub(crate) fn lost(&self) -> Vec<PathBuf> {
        self.archived().as_ref().map(lost).unwrap_or_default()
    }

    /// Returns the archive's tar of the ignored files.
    fn tar(&self) -> PathBuf {
        archives(self.environment)
            .ok()
            .zip(self.archived())
            .map(|(archives, archive)| archives.tar_of(&archive))
            .unwrap_or_default()
    }

    /// Returns the command that finishes the unfinished archive of the name.
    /// Records that cannot be read give `mxv archive -w`, which then names
    /// what is wrong with them.
    pub(crate) fn finisher(&self) -> Finisher {
        let read = || -> Result<(Records, ArchiveRecords), MxvFailure> {
            let live = multiverse::Store::new(self.environment.records()?).list()?;
            Ok((live, archives(self.environment)?.list()?))
        };
        read().map_or(Finisher::Archive, |(live, archives)| {
            Finisher::of(&live, &archives, self.name)
        })
    }

    /// Returns the workspace of the name, or `None` when mxv finds none or
    /// cannot read its record.
    fn live(&self) -> Option<Workspace> {
        let records = self.environment.records().ok()?;
        multiverse::Store::new(records).read(self.name).ok()?
    }

    /// Returns the archive of the name, or `None` when mxv finds none or
    /// cannot read its record.
    fn archived(&self) -> Option<Archive> {
        archives(self.environment).ok()?.read(self.name).ok()?
    }

    /// Returns the workspace that holds the name of the archive that a
    /// restore refuses.
    fn occupant(&self) -> Occupant {
        self.archived()
            .zip(self.live())
            .and_then(|(archive, workspace)| gone_since(&archive, &workspace))
            .map_or(Occupant::Workspace, Occupant::Partly)
    }

    /// Returns what holds the pins of the archived checkout `folder`.
    fn pin_holder(&self, folder: &str) -> PinHolder {
        let archive = self.archived();
        let checkout = archive
            .iter()
            .flat_map(|archive| &archive.checkouts)
            .find(|checkout| checkout.folder == folder);
        match checkout.map(|checkout| (&checkout.mirror, &checkout.source)) {
            Some((Some(mirror), _)) => PinHolder::Mirror(mirror.clone()),
            Some((None, source)) => PinHolder::Repository(source.clone()),
            None => PinHolder::Repository(PathBuf::new()),
        }
    }

    /// Returns the archive's copy of the file `path`.
    fn copy_of(&self, path: &str) -> PathBuf {
        archives(self.environment)
            .ok()
            .zip(self.archived())
            .map_or_else(
                || PathBuf::from(path),
                |(archives, archive)| archives.copy_of(&archive, path),
            )
    }

    /// Returns the checkout `folder` of the workspace.
    fn checkout(&self, folder: &str) -> Option<Checkout> {
        self.live()?
            .checkouts
            .into_iter()
            .find(|checkout| checkout.name == folder)
    }

    /// Returns the value of `--repo` with which `mxv new` makes the mirror of
    /// the checkout `folder` again, or `None` when mxv does not know it.
    fn repo_of_mirror(&self, folder: &str) -> Option<PathBuf> {
        let workspaces = configured(self.environment).ok()?;
        workspaces.repo_of_mirror(&self.checkout(folder)?)
    }

    /// Returns the repairs of the checkout `folder`, which an archive cannot
    /// read for `reason`, the one that loses nothing first.
    fn repairs(&self, folder: &str, reason: &UnusableReason) -> Vec<Repair> {
        let mirrors = self.environment.mirrors().ok();
        if *reason == UnusableReason::AddUnfinished
            && let Some(workspace) = self.live()
            && let Some(MxvFailure::Incomplete { resume, .. }) =
                add::unfinished(&workspace, mirrors.as_deref())
        {
            return vec![Repair::Resume(resume)];
        }
        let path = self
            .checkout(folder)
            .map_or_else(|| PathBuf::from(folder), |checkout| checkout.path);
        let checkout = self.checkout(folder);
        let clone = checkout
            .as_ref()
            .is_some_and(|checkout| !checkout.made.is_worktree());
        if clone && *reason == UnusableReason::NotListed {
            return vec![Repair::Hand(linked_clone(&path))];
        }
        let source = checkout.map(|checkout| checkout.source);
        vec![Repair::Hand(by_hand(
            &path,
            source.as_deref().unwrap_or(&path),
            reason,
        ))]
    }
}

/// Returns each repository and mirror that held a pin of `archive` and is
/// not there, so putting it back brings the pins back.
pub(crate) fn lost(archive: &Archive) -> Vec<PathBuf> {
    let mut lost: Vec<PathBuf> = archive
        .checkouts
        .iter()
        .map(|checkout| checkout.pin_repository().to_path_buf())
        .filter(|holder| !holder.is_dir())
        .collect();
    lost.dedup();
    lost
}

/// Returns what `archive`, which holds the name of `live`, is to it.
fn holder(archive: &Archive, live: Option<&Workspace>) -> Holder {
    if archive.state != ArchiveState::Archived {
        return if archive.counts_as_retired() {
            Holder::Retired(lost(archive))
        } else {
            Holder::Retiring
        };
    }
    let Some(live) = live else {
        return Holder::Older;
    };
    match health::rebuilt(archive, live) {
        Rebuilt::Whole => Holder::Rebuilt,
        Rebuilt::Partly => Holder::Partly(gone(live)),
        Rebuilt::Unrelated => Holder::Older,
    }
}

/// Returns the directory of `workspace` that is gone since a restore rebuilt
/// the workspace from `archive`, or `None` for another workspace and for one
/// that is whole.
fn gone_since(archive: &Archive, workspace: &Workspace) -> Option<PathBuf> {
    (health::rebuilt(archive, workspace) == Rebuilt::Partly).then(|| gone(workspace))
}

/// Returns the first directory of `workspace`, which is partly gone, that is
/// gone: its own, or a checkout's.
fn gone(workspace: &Workspace) -> PathBuf {
    let checkouts = workspace.checkouts.iter().map(|checkout| &checkout.path);
    std::iter::once(&workspace.path)
        .chain(checkouts)
        .find(|path| !path.is_dir())
        .unwrap_or(&workspace.path)
        .clone()
}

/// Returns the repair of the clone at `path`, whose `.git` is no directory,
/// as when its git directory is somewhere else.
fn linked_clone(path: &Path) -> String {
    format!(
        "put the .git directory of the clone {} back in it, because its .git is no directory, and an archive reads only a clone that holds its repository itself",
        seen(path)
    )
}

/// Returns the repair by hand of the checkout at `path`, whose repository is
/// `source` when it is a worktree, and which an archive cannot read for
/// `reason`. It holds a git command only where mxv read what makes the command
/// work and lose nothing: `UnusableReason::GitFileLost` and
/// `UnusableReason::Locked` both say that the repository lists the worktree.
/// Otherwise it says what is wrong and what to put back.
fn by_hand(path: &Path, source: &Path, reason: &UnusableReason) -> String {
    let (at, repository) = (seen(path), seen(source));
    match reason {
        UnusableReason::RepositoryGone => format!(
            "put the repository {repository} back, because the checkout {at} is a worktree of it"
        ),
        UnusableReason::GitFileLost => format!(
            "write the .git file of the worktree {at} with {}",
            git_in(source, &[&"worktree", &"repair"], "", "worktree repair")
        ),
        // The lock keeps git from pruning its entry of the worktree, which can
        // be all that names a commit, so the directory comes back first.
        UnusableReason::Locked(_) if !path.is_dir() => format!(
            "put the directory {at} back, which is gone, and leave the lock of the worktree until then"
        ),
        UnusableReason::Locked(_) => format!(
            "when nothing else uses the checkout {at}, whose directory is there, unlock it with {}",
            git_in(
                source,
                &[&"worktree", &"unlock", &path],
                "",
                "worktree unlock"
            )
        ),
        UnusableReason::DirectoryGone => format!("put the directory {at} back"),
        UnusableReason::GitGone | UnusableReason::RemovalStopped => {
            format!("put the .git of the checkout {at} back, which is gone")
        }
        UnusableReason::GitUnreadable => format!(
            "put the .git of the checkout {at} back as it was, because it is there and git cannot read a repository through it"
        ),
        UnusableReason::NotListedHead | UnusableReason::NotListed => format!(
            "put back the repository that the worktree {at} was made from when another one is at {repository} now, or else what git kept there about the worktree, because the repository at {repository} does not list it; keep a copy of the worktree's files first"
        ),
        UnusableReason::GitReplaced => format!(
            "put the .git file of the worktree {at} back, because a .git directory of another repository is in its place; keep that directory somewhere else when you need it"
        ),
        UnusableReason::NoCommit => format!(
            "give the checkout {at} a commit, because its HEAD names none: commit to its branch, or save its files and switch it to a branch that holds a commit"
        ),
        UnusableReason::Submodule(submodule) => format!(
            "push the commits of the submodule {} in {at}, and copy its ignored files somewhere else. Only a person decides to deinitialise it with git, which deletes every file in it",
            in_quotes(submodule)
        ),
        UnusableReason::Link(link) => format!(
            "put the directory that the symbolic link {} points to in the link's place",
            seen(link)
        ),
        UnusableReason::Blocked(entries) => format!(
            "give yourself read and write access to {} in the workspace's directory",
            crate::question::listed(entries)
        ),
        UnusableReason::ManifestLinked(manifest) => format!(
            "put a copy of the workspace manifest {} in its place, which has no other link",
            seen(manifest)
        ),
        UnusableReason::AddUnfinished | UnusableReason::Unexpected(_) | _ => {
            format!("repair the checkout {at} with git")
        }
    }
}
