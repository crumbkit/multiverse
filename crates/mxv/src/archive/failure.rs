//! The failures of `mxv archive`, `mxv restore` and `mxv remove --archived`,
//! each with a stable code and a next step (KIT-3).

use std::fmt;
use std::path::PathBuf;

use crumbkit::{Code, FieldValue};
use multiverse::{
    ArchiveRecords, FileStatus, Git, MirrorLoss, Records, RepoUrlError, Unkept, UnkeptKind,
    WorkspaceName,
};
use multiverse::{health, in_quotes, printable};

use crate::failures::add::Resume;
use crate::question::seen;

mod asked;
#[cfg(test)]
pub(crate) use asked::tests::texts as repair_texts;
mod document;
pub(crate) mod remedy;
mod steps;
pub(crate) use steps::{ARCHIVE_GOES, abandoned, goes, put_back, repaired, restore_changed};

pub(crate) use asked::{Asked, Given, lost as lost_holders};

/// The code of a name that no workspace or archive has.
pub const ARCHIVE_NOT_FOUND: Code = Code::from_spelling("mxv::archive::not_found");
/// The code of an archive whose name another archive holds.
pub const ARCHIVE_NAME_TAKEN: Code = Code::from_spelling("mxv::archive::name_taken");
/// The code of a checkout that differs from what the archive admitted.
pub const ARCHIVE_SOURCE_CHANGED: Code = Code::from_spelling("mxv::archive::source_changed");
/// The code of a clone whose mirror is gone, so nothing could hold its pin.
pub const ARCHIVE_MIRROR_MISSING: Code = Code::from_spelling("mxv::archive::mirror_missing");
/// The code of a workspace with work that an archive cannot keep.
pub const ARCHIVE_UNKEEPABLE: Code = Code::from_spelling("mxv::archive::unkeepable");
/// The code of a workspace that a process outside phase works in.
pub const ARCHIVE_IN_USE: Code = Code::from_spelling("mxv::archive::in_use");
/// The code of a checkout that an archive cannot read.
pub const ARCHIVE_CHECKOUT_UNUSABLE: Code = Code::from_spelling("mxv::archive::checkout_unusable");
/// The code of an archive that has not finished, for a command that needs
/// a finished one.
pub const ARCHIVE_UNFINISHED: Code = Code::from_spelling("mxv::archive::unfinished");
/// The code of an archive that has not finished and whose pins are gone,
/// so it cannot be finished.
pub const ARCHIVE_PINS_GONE: Code = Code::from_spelling("mxv::archive::pins_gone");
/// The code of an archive that stopped before it retired every checkout and
/// whose workspace was removed, so it cannot be finished.
pub const ARCHIVE_WORKSPACE_REMOVED: Code = Code::from_spelling("mxv::archive::workspace_removed");
/// The code of an archive whose move to a dated name a repair started and
/// did not finish.
pub const ARCHIVE_RENAME_UNFINISHED: Code = Code::from_spelling("mxv::archive::rename_unfinished");
/// The code of `--yes` with paths that only a repository's own `mxv.toml`
/// declares disposable.
pub const ARCHIVE_MANIFEST_DISPOSABLE: Code =
    Code::from_spelling("mxv::archive::manifest_disposable");
/// The code of an archive whose record would be larger than a record may be.
pub const ARCHIVE_RECORD_TOO_LARGE: Code = Code::from_spelling("mxv::archive::record_too_large");
/// The code of `--delete-volumes` for volumes that a live workspace uses.
pub const ARCHIVE_VOLUMES_IN_USE: Code = Code::from_spelling("mxv::archive::volumes_in_use");
/// The code of an archive or workspace that another command replaced or
/// changed after the question of `mxv remove --archived` or `mxv archive`.
pub const ARCHIVE_CHANGED: Code = Code::from_spelling("mxv::archive::changed");
/// The code of a restore of an archive that records an origin that mxv
/// does not fetch from, such as one with a query.
pub const ARCHIVE_ORIGIN_REFUSED: Code = Code::from_spelling("mxv::archive::origin_refused");
/// The code of a restore of a name that no archive has.
pub const RESTORE_NOT_FOUND: Code = Code::from_spelling("mxv::restore::not_found");
/// The code of a restore whose name or directory something else holds.
pub const RESTORE_NAME_TAKEN: Code = Code::from_spelling("mxv::restore::name_taken");
/// The code of a worktree's branch that moved after the archive.
pub const RESTORE_BRANCH_MOVED: Code = Code::from_spelling("mxv::restore::branch_moved");
/// The code of an archived commit that nothing holds any more.
pub const RESTORE_COMMIT_MISSING: Code = Code::from_spelling("mxv::restore::commit_missing");
/// The code of a restore of an archive that has not finished.
pub const RESTORE_UNFINISHED: Code = Code::from_spelling("mxv::restore::unfinished");
/// The code of a file of an archive that differs from its digest.
pub const RESTORE_ROOT_FILE_CHANGED: Code = Code::from_spelling("mxv::restore::root_file_changed");
/// The code of an ignored file whose copy in the archive is missing or
/// differs from its digest.
pub const RESTORE_IGNORED_DAMAGED: Code = Code::from_spelling("mxv::restore::ignored_damaged");
/// The code of a restore of a clone whose mirror is gone, which only
/// `--from-origin` rebuilds.
pub const RESTORE_MIRROR_MISSING: Code = Code::from_spelling("mxv::restore::mirror_missing");
/// The code of an ignored file whose path the rebuilt workspace already
/// holds.
pub const RESTORE_IGNORED_TAKEN: Code = Code::from_spelling("mxv::restore::ignored_taken");
/// The code of an archive that holds files that another program's archive
/// hook kept, which mxv cannot check.
pub const RESTORE_HOST_HOOK_MISSING: Code = Code::from_spelling("mxv::restore::host_hook_missing");

/// The archive that holds a name, which decides what a refusal of the name
/// gives as the way out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// The archive finished, and the workspace of its name is another one,
    /// so only the archive's removal frees the name.
    Older,
    /// The archive finished, and a restore rebuilt the workspace of its name
    /// from it and stopped before it deleted the archive. `mxv restore`
    /// finishes the restore, which frees the name.
    Rebuilt,
    /// The archive finished, a restore rebuilt the workspace of its name
    /// from it, and this directory of the workspace is gone since, so the
    /// archive may hold the only copies of the workspace's files.
    Partly(PathBuf),
    /// The archive retired every checkout and did not finish, or an older
    /// mxv left it retiring, so beside a newer workspace `mxv repair`
    /// finishes it under a dated name, or moves it aside when a pin is
    /// gone. These repositories and mirrors held a pin and are not there.
    Retired(Vec<PathBuf>),
    /// The archive stopped before it retired every checkout, so beside a
    /// newer workspace `mxv repair` moves it aside.
    Retiring,
}

/// The command that finishes an unfinished archive, which `mxv list
/// --archived` names as its repair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finisher {
    /// `mxv archive -w NAME` finishes or resumes the archive.
    Archive,
    /// `mxv repair NAME` moves the archive aside, or finishes it, such as
    /// under a dated name beside a newer workspace. It deletes nothing.
    Repair,
    /// `mxv repair NAME` abandons the archive, which stopped before it
    /// deleted a checkout: it deletes the archive's record, pins and copies
    /// of ignored files. It asks only that each checkout's directory is
    /// there, so the archive can hold the only copy of work.
    Abandon,
}

impl Finisher {
    /// Returns the command that finishes the unfinished archive `name` of
    /// `archives`, or moves it aside, when no workspace has the name.
    pub(crate) fn without_workspace(archives: &ArchiveRecords, name: &WorkspaceName) -> Self {
        Self::of(&Records::default(), archives, name)
    }

    /// Returns the command that finishes the unfinished archive `name` of
    /// `archives` beside the workspaces of `records`: `mxv repair` when
    /// `mxv list --archived` names it as the archive's repair, such as for an
    /// archive whose workspace was removed before it retired every checkout
    /// or whose pins are gone, and `mxv archive -w` otherwise.
    pub(crate) fn of(records: &Records, archives: &ArchiveRecords, name: &WorkspaceName) -> Self {
        let broken = health::classify(&Git, records, archives).archives;
        let found = broken
            .into_iter()
            .find(|broken| broken.name == name.as_str());
        match found.map(|broken| (broken.problem, broken.repair)) {
            Some((health::Problem::ArchiveNotStarted, _)) => Self::Abandon,
            Some((_, Some(health::Repair::Repair(_)))) => Self::Repair,
            _ => Self::Archive,
        }
    }
}

/// What holds the name or the directory of an archive that a restore
/// refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Occupant {
    /// Something at the path of the workspace's directory.
    Directory,
    /// Another workspace of the name.
    Workspace,
    /// The workspace that an earlier restore rebuilt from the archive, whose
    /// directory at this path is gone since.
    Partly(PathBuf),
}

/// What makes a checkout that an archive cannot read one that it can.
#[derive(Debug)]
pub(crate) enum Repair {
    /// This repair by hand.
    Hand(String),
    /// The `mxv add` that finishes the unfinished checkout of the workspace.
    Resume(Box<Resume>),
}

/// The repository or mirror that holds the pins of a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PinHolder {
    /// The person's repository of a worktree.
    Repository(PathBuf),
    /// The mirror of a clone.
    Mirror(PathBuf),
}

/// Why an archive or a restore stopped.
#[derive(Debug)]
pub(crate) enum ArchiveFailure {
    /// No workspace or archive has the name.
    NotFound {
        /// The name.
        name: String,
    },
    /// An archive holds the name.
    NameTaken {
        /// The name.
        name: String,
        /// The archive that holds the name.
        holder: Holder,
    },
    /// A checkout differs from what the archive admitted.
    SourceChanged {
        /// The workspace's name.
        name: String,
        /// The checkout's folder.
        folder: String,
        /// What differs.
        differences: Vec<String>,
        /// What the caller gave.
        given: Given,
    },
    /// The mirrors of an archive's clones are gone, and the restore may not
    /// fetch.
    RestoreMirrorMissing {
        /// The archive's name.
        name: String,
        /// Each checkout whose mirror is gone.
        checkouts: Vec<MirrorLoss>,
        /// What the caller gave.
        given: Given,
    },
    /// A clone's mirror is gone.
    MirrorMissing {
        /// The checkout's folder.
        folder: String,
        /// The mirror.
        mirror: String,
        /// The repository or origin whose `mxv new` makes the mirror again, or
        /// `None` when mxv does not know it.
        repo: Option<PathBuf>,
        /// What the caller gave.
        given: Given,
        /// The workspace's name.
        name: String,
    },
    /// The workspace holds work that the archive cannot keep.
    Unkeepable {
        /// The workspace's name.
        name: String,
        /// Each thing that the archive cannot keep.
        items: Vec<Unkept>,
        /// What the caller gave.
        given: Given,
        /// Each path that only a repository's `mxv.toml` declares disposable,
        /// which `--force` deletes too.
        manifest: Vec<String>,
    },
    /// A process outside phase works in the workspace.
    InUse {
        /// The workspace's name.
        name: String,
        /// Which process, in a clause.
        reason: String,
        /// What the caller gave.
        given: Given,
    },
    /// A checkout cannot be read.
    Unusable {
        /// The checkout's folder.
        folder: String,
        /// Why, in a clause.
        reason: String,
        /// The workspace's name.
        name: String,
        /// The repairs, the one that loses nothing first.
        repairs: Vec<Repair>,
        /// What the caller gave.
        given: Given,
    },
    /// The archive has not finished.
    Unfinished {
        /// The name.
        name: String,
        /// The command that finishes the archive.
        finisher: Finisher,
        /// Each repository and mirror that held a pin and is not there.
        lost: Vec<PathBuf>,
    },
    /// The archive has not finished, and the pin of no checkout names its
    /// commit any more.
    PinsGone {
        /// The name.
        name: String,
        /// What the caller gave.
        given: Given,
        /// Each repository and mirror that held a pin and is not there.
        lost: Vec<PathBuf>,
    },
    /// The archive stopped before it retired every checkout, and its
    /// workspace was removed.
    WorkspaceRemoved {
        /// The name.
        name: String,
    },
    /// A repair started to move the archive to a dated name and did not
    /// finish, so another record holds the same archive.
    RenameUnfinished {
        /// The name.
        name: String,
        /// The name of the other record.
        other: String,
    },
    /// `--yes` with paths that only a repository's `mxv.toml` declares
    /// disposable.
    ManifestDisposable {
        /// The workspace's name.
        name: String,
        /// The paths.
        paths: Vec<String>,
        /// What the caller gave.
        given: Given,
    },
    /// The record would be larger than a record may be.
    RecordTooLarge {
        /// The workspace's name.
        name: String,
        /// The size that the record would have, in bytes.
        bytes: u64,
        /// The largest record, in bytes.
        most: u64,
        /// What the caller gave.
        given: Given,
    },
    /// A live workspace has the stable id of the archive's volumes.
    VolumesInUse {
        /// The archive's name.
        name: String,
        /// The live workspace.
        workspace: String,
        /// What the caller gave.
        given: Given,
    },
    /// The archive of the name is not the one that the question was about.
    Changed {
        /// The archive's name.
        name: String,
        /// What the caller gave.
        given: Given,
    },
    /// The workspace or its archive is not what the question of `mxv
    /// archive` was about.
    WorkspaceChanged {
        /// The workspace's name.
        name: String,
        /// What the caller gave.
        given: Given,
    },
    /// No archive has the name.
    RestoreNotFound {
        /// The name.
        name: String,
    },
    /// The archive has not finished.
    RestoreUnfinished {
        /// The name.
        name: String,
        /// The command that finishes the archive.
        finisher: Finisher,
        /// Each repository and mirror that held a pin and is not there.
        lost: Vec<PathBuf>,
    },
    /// Something holds the name or the directory.
    RestoreNameTaken {
        /// The name.
        name: String,
        /// The directory.
        path: String,
        /// What holds the name or the directory.
        occupant: Occupant,
        /// What the caller gave.
        given: Given,
    },
    /// A worktree's branch moved.
    BranchMoved {
        /// The archive's name.
        name: String,
        /// The checkout's folder.
        folder: String,
        /// The branch.
        branch: String,
        /// The pinned commit.
        pinned: String,
        /// The branch's commit now.
        tip: String,
        /// The repository that holds the branch.
        repository: PathBuf,
        /// What the caller gave.
        given: Given,
    },
    /// The archived commit is gone.
    CommitMissing {
        /// The archive's name.
        name: String,
        /// The checkout's folder.
        folder: String,
        /// The commit.
        commit: String,
        /// What held the commit.
        holder: PinHolder,
        /// What the caller gave.
        given: Given,
    },
    /// A file of the archive changed.
    RootFileChanged {
        /// The archive's name.
        name: String,
        /// The file.
        path: String,
        /// The archive's copy of the file.
        copy: PathBuf,
        /// What the caller gave.
        given: Given,
    },
    /// The archive's copy of an ignored file is missing or differs from
    /// its digest.
    IgnoredDamaged {
        /// The archive's name.
        name: String,
        /// Each archived path, such as `app/.env`.
        paths: Vec<String>,
        /// What the caller gave.
        given: Given,
        /// The archive's tar of the ignored files.
        tar: PathBuf,
    },
    /// The rebuilt workspace already holds something at an ignored file's
    /// path.
    IgnoredTaken {
        /// The archive's name.
        name: String,
        /// Each archived path, such as `app/.env`.
        paths: Vec<String>,
        /// What the caller gave.
        given: Given,
    },
    /// The archive holds files that another program's archive hook kept.
    HostHookMissing {
        /// The archive's name.
        name: String,
        /// The name of the host profile that owned the workspace, or
        /// `unknown`.
        owner: String,
    },
    /// The repository of an archived worktree is not where it was.
    RepositoryGone {
        /// The archive's name.
        name: String,
        /// The repository.
        path: PathBuf,
        /// What the caller gave.
        given: Given,
    },
    /// The archive records an origin of a clone that mxv does not fetch
    /// from, which only an archive written by an older mxv can hold.
    OriginRefused {
        /// The archive's name.
        name: String,
        /// The folder of the clone whose origin it is.
        folder: String,
        /// Why the origin is refused. It holds no part of the origin.
        refusal: RepoUrlError,
        /// The file of the archive's record.
        record: PathBuf,
        /// What the caller gave.
        given: Given,
    },
}

/// Returns the mirror of each checkout in `checkouts`.
fn mirrors(checkouts: &[MirrorLoss]) -> FieldValue<'static> {
    FieldValue::list(
        checkouts
            .iter()
            .map(|loss| loss.mirror.display().to_string()),
    )
}

/// Returns each thing that only the lost mirror of a checkout in
/// `checkouts` held, after the checkout's folder.
fn lost(checkouts: &[MirrorLoss]) -> FieldValue<'static> {
    FieldValue::list(checkouts.iter().flat_map(|loss| {
        loss.items
            .iter()
            .map(|item| format!("{}: {item}", in_quotes(&loss.folder)))
    }))
}

/// Writes the message of [`ArchiveFailure::RestoreMirrorMissing`] for the
/// archive `name`, whose `checkouts` lost their mirrors.
fn fmt_mirrors_missing(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    checkouts: &[MirrorLoss],
) -> fmt::Result {
    write!(
        formatter,
        "mxv cannot restore {name}, because the mirror that held its pins is gone:"
    )?;
    for loss in checkouts {
        let folder = in_quotes(&loss.folder);
        write!(formatter, "\n- {folder}: {}", seen(&loss.mirror))?;
    }
    write!(
        formatter,
        "\nRestoring from origin would lose what only the mirror held, and it restores a commit only when origin holds it"
    )?;
    for loss in checkouts {
        let folder = in_quotes(&loss.folder);
        for item in &loss.items {
            write!(formatter, "\n- {folder}: {}", printable(item))?;
        }
    }
    Ok(())
}

/// Writes the message of [`ArchiveFailure::Unkeepable`] for the workspace
/// `name`, which holds `items` and the declared paths `manifest`.
fn fmt_unkeepable(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    items: &[Unkept],
    manifest: &[String],
) -> fmt::Result {
    write!(
        formatter,
        "mxv cannot archive {name}, because it holds work an archive cannot keep:"
    )?;
    for item in items {
        write!(formatter, "\n- {}", printable(&item_line(item)))?;
    }
    if !manifest.is_empty() {
        write!(
            formatter,
            "\nAn archive with --force also deletes {}, which only the repository's mxv.toml declares disposable",
            crate::question::listed(manifest)
        )?;
    }
    formatter.write_str(
        "\nEach archive deletes the build output that mxv knows, such as target/, and this one would keep everything else",
    )
}

/// Writes the message of [`ArchiveFailure::NameTaken`] for the name `name`,
/// which the archive that `holder` describes holds.
fn fmt_name_taken(formatter: &mut fmt::Formatter<'_>, name: &str, holder: &Holder) -> fmt::Result {
    let whose = match holder {
        Holder::Older => "it is of an older workspace",
        Holder::Rebuilt => {
            "a restore rebuilt the workspace from it and stopped before it deleted it"
        }
        Holder::Partly(_) => {
            "a restore rebuilt the workspace from it, and part of the workspace is gone since, so the archive may hold the only copies of its files"
        }
        Holder::Retired(_) => {
            "it is of an older workspace and has not finished; a repair finishes it under a dated name, or moves it aside when one of its pins is gone"
        }
        Holder::Retiring => {
            "it is of an older workspace and stopped before it retired every checkout; a repair moves it aside"
        }
    };
    write!(
        formatter,
        "an archive already holds the name {name}: {whose}"
    )
}

/// Writes the message of [`ArchiveFailure::RestoreNameTaken`] for the name
/// `name`, whose directory `path` holds what `occupant` says.
fn fmt_restore_name_taken(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    path: &str,
    occupant: &Occupant,
) -> fmt::Result {
    if *occupant == Occupant::Directory {
        let path = in_quotes(path);
        write!(formatter, "the directory {path} already exists")
    } else {
        write!(formatter, "a workspace already holds the name {name}")
    }
}

/// Writes the message of [`ArchiveFailure::OriginRefused`] for the archive
/// `name`.
fn fmt_origin_refused(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    refusal: RepoUrlError,
) -> fmt::Result {
    write!(
        formatter,
        "the archive of {name} records an origin {refusal}{}, so restore made nothing",
        match refusal {
            RepoUrlError::UserInfo | RepoUrlError::Query => ", which mxv does not fetch from",
            RepoUrlError::Scheme | RepoUrlError::Option | RepoUrlError::Malformed | _ => "",
        }
    )
}

impl fmt::Display for ArchiveFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { name } => write!(formatter, "no workspace or archive is named {name}"),
            Self::NameTaken { name, holder } => fmt_name_taken(formatter, name, holder),
            Self::SourceChanged {
                folder,
                differences,
                ..
            } => write!(
                formatter,
                "the checkout {} changed after mxv admitted it, and mxv put it back: {}",
                in_quotes(folder),
                crate::question::joined(differences, "; ")
            ),
            Self::MirrorMissing { folder, mirror, .. } => write!(
                formatter,
                "the mirror {} of the checkout {} is gone, so nothing could keep its commit",
                in_quotes(mirror),
                in_quotes(folder)
            ),
            Self::Unkeepable {
                name,
                items,
                manifest,
                ..
            } => fmt_unkeepable(formatter, name, items, manifest),
            Self::InUse { name, reason, .. } => write!(
                formatter,
                "the workspace {name} is in use: {}",
                printable(reason)
            ),
            Self::Unusable { folder, reason, .. } => {
                write!(
                    formatter,
                    "mxv cannot archive the checkout {}: {}",
                    in_quotes(folder),
                    printable(reason)
                )
            }
            Self::Unfinished { name, finisher, .. }
            | Self::RestoreUnfinished { name, finisher, .. } => {
                write!(formatter, "the archive of {name} stopped partway")?;
                match finisher {
                    Finisher::Archive => Ok(()),
                    Finisher::Repair => formatter.write_str(
                        "; a repair finishes it, or moves it aside and deletes nothing",
                    ),
                    Finisher::Abandon => formatter.write_str(
                        " before it deleted a checkout; a repair abandons it, which deletes its record, its pins and its copies of ignored files, and leaves the workspace as it stands",
                    ),
                }
            }
            Self::RenameUnfinished { name, other } => write!(
                formatter,
                "a repair stopped while it moved the archive {name}, so the record {other} holds the same archive and its files are split between the two; a repair finishes the move and then the archive"
            ),
            Self::PinsGone { name, .. } => write!(
                formatter,
                "the archive of {name} stopped partway, and the pins that keep its commits are gone, so mxv cannot finish it; a repair moves it aside and deletes nothing, and no restore then brings it back"
            ),
            Self::WorkspaceRemoved { name } => write!(
                formatter,
                "the archive of {name} stopped before it finished, and its workspace was removed, so mxv cannot finish it; a repair moves it aside and deletes nothing, and no restore then brings it back"
            ),
            Self::ManifestDisposable { name, paths, .. } => write!(
                formatter,
                "archiving {name} would delete {}, which only the repository's mxv.toml declares disposable, and --yes alone does not delete such paths",
                crate::question::listed(paths)
            ),
            Self::RecordTooLarge {
                name, bytes, most, ..
            } => write!(
                formatter,
                "the archive of {name} would need a record of {bytes} bytes, and a record holds at most {most} bytes"
            ),
            Self::VolumesInUse {
                name, workspace, ..
            } => write!(
                formatter,
                "the docker volumes of the archive {name} belong to the live workspace {workspace}"
            ),
            Self::Changed { name, .. } => write!(
                formatter,
                "the archive of {name} changed after mxv asked, so mxv deleted nothing"
            ),
            Self::WorkspaceChanged { name, .. } => write!(
                formatter,
                "the workspace or archive {name} changed, so mxv changed nothing"
            ),
            Self::RestoreNotFound { name } => write!(formatter, "no archive is named {name}"),
            Self::RestoreNameTaken {
                name,
                path,
                occupant,
                ..
            } => fmt_restore_name_taken(formatter, name, path, occupant),
            Self::BranchMoved {
                folder,
                branch,
                pinned,
                tip,
                ..
            } => write!(
                formatter,
                "the branch {} of {} points at {tip}, and the archive pinned {pinned}",
                in_quotes(branch),
                in_quotes(folder)
            ),
            Self::CommitMissing { folder, commit, .. } => write!(
                formatter,
                "the commit {commit} of {} is gone from every repository that mxv can read, so mxv cannot rebuild this checkout",
                in_quotes(folder)
            ),
            Self::RootFileChanged { path, .. } => write!(
                formatter,
                "the archive's copy of {} differs from its recorded digest",
                in_quotes(path)
            ),
            Self::IgnoredDamaged { paths, .. } => write!(
                formatter,
                "the archive's copy of {} is missing or differs from its recorded digest",
                crate::question::listed(paths)
            ),
            Self::IgnoredTaken { paths, .. } => write!(
                formatter,
                "the rebuilt workspace already holds {}",
                crate::question::listed(paths)
            ),
            Self::OriginRefused { name, refusal, .. } => {
                fmt_origin_refused(formatter, name, *refusal)
            }
            Self::RepositoryGone { path, .. } => {
                let path = seen(path);
                write!(
                    formatter,
                    "{path} is not a git repository with a working tree"
                )
            }
            Self::HostHookMissing { name, owner } => write!(
                formatter,
                "the archive of {name} holds files that the host {owner} kept, and mxv has no hook to check them, so it restored nothing"
            ),
            Self::RestoreMirrorMissing {
                name, checkouts, ..
            } => fmt_mirrors_missing(formatter, name, checkouts),
        }
    }
}

impl std::error::Error for ArchiveFailure {}

/// Returns `bytes` in the largest binary unit that it reaches, such as
/// `412 MiB`, rounded down.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    UNITS.iter().find(|(unit, _)| bytes >= *unit).map_or_else(
        || format!("{bytes} bytes"),
        |(unit, name)| format!("{} {name}", bytes / unit),
    )
}

/// Returns the line of the refusal that names `item`, with what keeps it,
/// from [`remedy::of`].
fn item_line(item: &Unkept) -> String {
    let remedy = remedy::of(&item.dir, &item.kind);
    let mut item = item.clone();
    item.kind = in_kind_quotes(item.kind);
    item.folder = in_quotes(&item.folder);
    match &item.kind {
        UnkeptKind::TooLarge {
            path,
            bytes,
            most,
            status,
        } => {
            let what = match status {
                FileStatus::Untracked => "the untracked file",
                FileStatus::Ignored => "the ignored file",
                FileStatus::Tracked => "the file",
                _ => "the file",
            };
            format!(
                "{}: {what} {path} is {}, over archive_max_file ({}). {remedy}",
                item.folder,
                size(*bytes),
                size(*most)
            )
        }
        UnkeptKind::Root { entry } => {
            format!("root: {entry} is an entry that mxv cannot copy, such as a socket. {remedy}")
        }
        UnkeptKind::Paused { .. }
        | UnkeptKind::Nested { .. }
        | UnkeptKind::Submodule { .. }
        | UnkeptKind::Hidden { .. }
        | UnkeptKind::Unlisted { .. }
        | UnkeptKind::Ignored { .. }
        | _ => format!("{item}. {remedy}"),
    }
}

/// Returns `kind` with each name and path that it holds as [`in_quotes`]
/// shows it, for the message and for the lines of the `items` field.
fn in_kind_quotes(mut kind: UnkeptKind) -> UnkeptKind {
    match &mut kind {
        UnkeptKind::Paused { at: path, .. } if path.is_empty() => {}
        UnkeptKind::Submodule { path, work } => {
            *path = in_quotes(path);
            *work = in_quotes(work);
        }
        UnkeptKind::Paused { at: path, .. }
        | UnkeptKind::Nested { path }
        | UnkeptKind::TooLarge { path, .. }
        | UnkeptKind::Hidden { path, .. }
        | UnkeptKind::Unlisted { path }
        | UnkeptKind::Ignored { path }
        | UnkeptKind::Root { entry: path } => *path = in_quotes(path),
        _ => {}
    }
    kind
}
