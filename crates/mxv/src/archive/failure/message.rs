//! The sentence that each [`ArchiveFailure`] prints.

use std::fmt;

use multiverse::{FileStatus, MirrorLoss, RepoUrlError, Unkept, UnkeptKind, in_quotes, printable};

use super::{ArchiveFailure, Finisher, Holder, Occupant, remedy};
use crate::question::seen;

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
        write!(formatter, "\n- {}", printable(&item_line(item, items)))?;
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
                "mxv stopped while it moved the archive {name} to its dated name, so the record {other} holds the same archive and its files are split between the two; a repair finishes the move and then the archive"
            ),
            Self::PinsGone { name, .. } => write!(
                formatter,
                "the archive of {name} stopped partway, and the pins that keep its commits are gone, so mxv cannot finish it; a repair moves it aside and deletes nothing, and no restore then brings it back"
            ),
            Self::WorkspaceRemoved { name } => write!(
                formatter,
                "the archive of {name} stopped before it finished, and its workspace was removed, so mxv cannot finish it; a repair moves it aside and deletes nothing, and no restore then brings it back"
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
            Self::Changed { name, .. } | Self::ExpiryChanged { name } => write!(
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
/// from [`remedy::of`]. `items` are all the items of the refusal.
pub(super) fn item_line(item: &Unkept, items: &[Unkept]) -> String {
    let remedy = remedy::of_item(item, items);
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
        | UnkeptKind::Unread(_)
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
        UnkeptKind::Submodule { path, work, .. } => {
            *path = in_quotes(path);
            *work = in_quotes(work);
        }
        UnkeptKind::Nested { path, held } => {
            *path = in_quotes(path);
            for commit in held {
                *commit = in_quotes(commit);
            }
        }
        // The sentence prints the two as one path.
        UnkeptKind::Hidden { at, path, .. } => {
            *path = in_quotes(&format!("{at}{path}"));
            at.clear();
        }
        UnkeptKind::Paused { at: path, .. }
        | UnkeptKind::TooLarge { path, .. }
        | UnkeptKind::Unlisted { path }
        | UnkeptKind::Ignored { path }
        | UnkeptKind::Root { entry: path } => *path = in_quotes(path),
        UnkeptKind::Unread(_) | _ => {}
    }
    kind
}
