//! The command that archive, restore or removal of an archive refused: what
//! the caller gave to it, and the records that decide the next step. The
//! step of a refusal repeats what the caller gave, and every condition here
//! is the library's own, so a step that mxv prints is one that mxv takes.

use std::path::{Path, PathBuf};

use crumbkit::{Call, Yes};
use multiverse::health::{self, Rebuilt};
use multiverse::{
    Archive, ArchivePlanned, ArchiveRecords, ArchiveRefusal, ArchiveState, Checkout, Records,
    RestoreRefusal, UnusableReason, Workspace, WorkspaceName,
};

use super::super::{ArchiveArgs, RestoreArgs, archives};
use super::{ArchiveFailure, Finisher, Holder, Occupant, PinHolder, Repair};
use crate::cli::RemoveArgs;
use crate::command::{Word, git_in, line};
use crate::environment::Environment;
use crate::failures::{MxvFailure, add};
use crate::question::seen;
use crate::verbs::configured;

#[cfg(test)]
mod tests;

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

    /// Returns `mxv` with `words` and these flags.
    pub(super) fn call(self, words: &[&str]) -> Call {
        let flags = [
            (self.force, "--force"),
            (self.from_origin, "--from-origin"),
            (self.delete_volumes, "--delete-volumes"),
            (self.yes, "--yes"),
            (self.dry_run, "--dry-run"),
        ];
        let flags = flags.iter().filter(|(given, _)| *given);
        let words = words.iter().chain(flags.map(|(_, flag)| flag));
        Call::typed(words.map(|word| (*word).to_owned()).collect())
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
        match refusal {
            ArchiveRefusal::NameTaken(archive) => ArchiveFailure::NameTaken {
                name,
                holder: holder(&archive, self.live().as_ref()),
            },
            ArchiveRefusal::PinsGone(_) => ArchiveFailure::PinsGone { name },
            ArchiveRefusal::WorkspaceRemoved(_) => ArchiveFailure::WorkspaceRemoved { name },
            ArchiveRefusal::RenameUnfinished(other) => ArchiveFailure::RenameUnfinished {
                name,
                other: other.name.to_string(),
            },
            ArchiveRefusal::MirrorMissing { folder, mirror } => ArchiveFailure::MirrorMissing {
                repo: self.repo_of_mirror(&folder),
                folder,
                mirror: mirror.display().to_string(),
            },
            ArchiveRefusal::Unusable { folder, reason } => ArchiveFailure::Unusable {
                name,
                repairs: self.repairs(&folder, &reason),
                folder,
                reason: reason.to_string(),
            },
            ArchiveRefusal::Unkeepable(found) => ArchiveFailure::Unkeepable {
                name,
                items: found.items,
                given: self.given,
            },
            ArchiveRefusal::SourceChanged {
                folder,
                differences,
            } => ArchiveFailure::SourceChanged {
                name,
                folder,
                differences,
            },
            ArchiveRefusal::RecordTooLarge { bytes, most } => {
                ArchiveFailure::RecordTooLarge { name, bytes, most }
            }
            ArchiveRefusal::NotFound | ArchiveRefusal::Creating => {
                ArchiveFailure::NotFound { name }
            }
            _ => ArchiveFailure::NotFound { name },
        }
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
            },
            RestoreRefusal::NameTaken { path, record } => ArchiveFailure::RestoreNameTaken {
                name,
                path: path.display().to_string(),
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
            },
            RestoreRefusal::CommitMissing { folder, commit } => ArchiveFailure::CommitMissing {
                name,
                holder: self.pin_holder(&folder),
                folder,
                commit,
            },
            RestoreRefusal::RootFileChanged { path } => ArchiveFailure::RootFileChanged {
                name,
                copy: self.copy_of(&path),
                path,
            },
            RestoreRefusal::IgnoredDamaged { paths } => {
                ArchiveFailure::IgnoredDamaged { name, paths, given }
            }
            RestoreRefusal::IgnoredTaken { paths } => ArchiveFailure::IgnoredTaken { name, paths },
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
            },
            RestoreRefusal::NotFound
            | RestoreRefusal::HostFilesDamaged { .. }
            | RestoreRefusal::HostCheckFailed { .. } => ArchiveFailure::RestoreNotFound { name },
            _ => ArchiveFailure::RestoreNotFound { name },
        }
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
        let texts = match self.checkout(folder) {
            _ if of_directory(reason) => vec![at_no_checkout(folder, reason)],
            Some(checkout) => by_hand(&checkout, mirrors.as_deref(), reason),
            None => vec![at_no_checkout(folder, reason)],
        };
        texts.into_iter().map(Repair::Hand).collect()
    }
}

/// Returns what `archive`, which holds the name of `live`, is to it.
fn holder(archive: &Archive, live: Option<&Workspace>) -> Holder {
    if archive.state != ArchiveState::Archived {
        return if archive.counts_as_retired() {
            Holder::Retired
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

/// Returns the repair of what an archive cannot read for `reason` when no
/// checkout of the record is `folder`, as for an entry of the
/// workspace's own directory.
fn at_no_checkout(folder: &str, reason: &UnusableReason) -> String {
    match reason {
        UnusableReason::Link(path) => unlinked(path),
        UnusableReason::Blocked(entries) => format!(
            "give yourself read and write access to {} in the workspace's directory",
            crate::question::listed(entries)
        ),
        UnusableReason::ManifestLinked(manifest) => format!(
            "put a copy of the workspace manifest {} in its place, which has no other link",
            seen(manifest)
        ),
        UnusableReason::AddUnfinished
        | UnusableReason::DirectoryGone
        | UnusableReason::RepositoryGone
        | UnusableReason::GitGone
        | UnusableReason::GitUnreadable
        | UnusableReason::RemovalStopped
        | UnusableReason::NoCommit
        | UnusableReason::Locked(_)
        | UnusableReason::NotListed
        | UnusableReason::Submodule(_)
        | UnusableReason::Unexpected(_)
        | _ => format!("repair {} with git", multiverse::printable(folder)),
    }
}

/// Reports whether `reason` is about the workspace's own directory, which
/// a refusal names `root`, as a checkout's folder may read too.
const fn of_directory(reason: &UnusableReason) -> bool {
    matches!(
        reason,
        UnusableReason::Blocked(_) | UnusableReason::ManifestLinked(_)
    )
}

/// Returns the repair of a symbolic link at `path`.
fn unlinked(path: &Path) -> String {
    format!(
        "put the directory that the symbolic link {} points to in the link's place",
        seen(path)
    )
}

/// Returns the repairs by hand of `checkout`, which an archive cannot read
/// for `reason`, the one that loses nothing first. `mirrors` is the directory
/// of the mirrors.
fn by_hand(checkout: &Checkout, mirrors: Option<&Path>, reason: &UnusableReason) -> Vec<String> {
    let (path, source) = (checkout.path.as_path(), checkout.source.as_path());
    let at = seen(path);
    let worktree = checkout.made.is_worktree();
    // git makes a worktree again at its branch, which the repository keeps.
    let made_again = |options: &[&str]| {
        let options = options.iter().map(|option| option as &dyn Word);
        let words: Vec<&dyn Word> = [&"worktree" as &dyn Word, &"add"]
            .into_iter()
            .chain(options)
            .chain([&path as &dyn Word, &checkout.branch])
            .collect();
        git_in(source, &words, "", "worktree add")
    };
    match reason {
        UnusableReason::RepositoryGone => vec![format!(
            "put the repository {} back, because the checkout {at} is a worktree of it",
            seen(source)
        )],
        UnusableReason::DirectoryGone if worktree => vec![
            format!("put the directory {at} back"),
            format!(
                "make the worktree with {}, which has the commits of its branch and no uncommitted work",
                made_again(&["--force"])
            ),
        ],
        UnusableReason::DirectoryGone => {
            let mut repairs = vec![format!("put the directory {at} back")];
            let origin = checkout
                .mirror()
                .zip(mirrors)
                .and_then(|(mirror, mirrors)| add::recorded_origin(mirror, mirrors));
            if let Some(clone) = origin.and_then(|origin| line("git", &[&"clone", &origin, &path]))
            {
                repairs.push(format!(
                    "make a new clone with `{clone}`, which has only what origin holds"
                ));
            }
            repairs
        }
        UnusableReason::GitGone | UnusableReason::RemovalStopped if worktree => vec![format!(
            "write the .git file of {at} with {}",
            git_in(source, &[&"worktree", &"repair"], "", "worktree repair")
        )],
        UnusableReason::GitUnreadable | UnusableReason::NotListed if worktree => vec![format!(
            "move {at} aside, make the worktree with {}, and copy the files that you changed into it",
            made_again(&[])
        )],
        UnusableReason::GitGone
        | UnusableReason::RemovalStopped
        | UnusableReason::GitUnreadable
        | UnusableReason::NotListed => {
            vec![format!("put the .git directory of the clone {at} back")]
        }
        UnusableReason::NoCommit => vec![format!(
            "commit to the branch of {at}, or switch to one that holds a commit with {}",
            git_in(path, &[&"switch"], "<BRANCH>", "switch")
        )],
        UnusableReason::Locked(_) => vec![format!(
            "when nothing else uses the checkout, unlock it with {}",
            git_in(
                source,
                &[&"worktree", &"unlock", &path],
                "",
                "worktree unlock"
            )
        )],
        UnusableReason::Link(link) => vec![unlinked(link)],
        UnusableReason::Submodule(submodule) => vec![format!(
            "push the work of the submodule that you want to keep, and clear its files from the checkout with {}",
            git_in(
                path,
                &[&"submodule", &"deinit", &"--", submodule],
                "",
                "submodule deinit"
            )
        )],
        UnusableReason::AddUnfinished
        | UnusableReason::Blocked(_)
        | UnusableReason::ManifestLinked(_)
        | UnusableReason::Unexpected(_)
        | _ => vec![format!("repair the checkout {at} with git")],
    }
}
