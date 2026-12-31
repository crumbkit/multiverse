//! The code, the steps and the fields of each [`ArchiveFailure`], as the
//! failure document holds them.

use crumbkit::{Code, Failure, Field, FieldValue, Recovery};
use multiverse::{MirrorLoss, in_quotes};

use super::message::item_line;
use super::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_IN_USE, ARCHIVE_MIRROR_MISSING,
    ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED, ARCHIVE_PINS_GONE,
    ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_RENAME_UNFINISHED, ARCHIVE_SOURCE_CHANGED,
    ARCHIVE_UNFINISHED, ARCHIVE_UNKEEPABLE, ARCHIVE_VOLUMES_IN_USE, ARCHIVE_WORKSPACE_REMOVED,
    ArchiveFailure, RESTORE_BRANCH_MOVED, RESTORE_COMMIT_MISSING, RESTORE_HOST_HOOK_MISSING,
    RESTORE_IGNORED_DAMAGED, RESTORE_IGNORED_TAKEN, RESTORE_MIRROR_MISSING, RESTORE_NAME_TAKEN,
    RESTORE_NOT_FOUND, RESTORE_ROOT_FILE_CHANGED, RESTORE_UNFINISHED, steps,
};
use crate::failures::{REPOSITORY_NOT_FOUND, shown};

impl ArchiveFailure {
    /// Every code that an [`ArchiveFailure`] returns.
    pub(crate) const CODES: &[Code<'static>] = &[
        ARCHIVE_NOT_FOUND,
        ARCHIVE_NAME_TAKEN,
        ARCHIVE_SOURCE_CHANGED,
        RESTORE_MIRROR_MISSING,
        ARCHIVE_MIRROR_MISSING,
        ARCHIVE_UNKEEPABLE,
        ARCHIVE_IN_USE,
        ARCHIVE_CHECKOUT_UNUSABLE,
        ARCHIVE_UNFINISHED,
        ARCHIVE_PINS_GONE,
        ARCHIVE_WORKSPACE_REMOVED,
        ARCHIVE_RENAME_UNFINISHED,
        ARCHIVE_RECORD_TOO_LARGE,
        ARCHIVE_VOLUMES_IN_USE,
        ARCHIVE_CHANGED,
        RESTORE_NOT_FOUND,
        RESTORE_UNFINISHED,
        RESTORE_NAME_TAKEN,
        RESTORE_BRANCH_MOVED,
        RESTORE_COMMIT_MISSING,
        RESTORE_ROOT_FILE_CHANGED,
        RESTORE_IGNORED_DAMAGED,
        RESTORE_IGNORED_TAKEN,
        RESTORE_HOST_HOOK_MISSING,
        ARCHIVE_ORIGIN_REFUSED,
    ];
}

impl Failure for ArchiveFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::NotFound { .. } => ARCHIVE_NOT_FOUND,
            Self::NameTaken { .. } => ARCHIVE_NAME_TAKEN,
            Self::SourceChanged { .. } => ARCHIVE_SOURCE_CHANGED,
            Self::RestoreMirrorMissing { .. } => RESTORE_MIRROR_MISSING,
            Self::MirrorMissing { .. } => ARCHIVE_MIRROR_MISSING,
            Self::Unkeepable { .. } => ARCHIVE_UNKEEPABLE,
            Self::InUse { .. } => ARCHIVE_IN_USE,
            Self::Unusable { .. } => ARCHIVE_CHECKOUT_UNUSABLE,
            Self::Unfinished { .. } => ARCHIVE_UNFINISHED,
            Self::PinsGone { .. } => ARCHIVE_PINS_GONE,
            Self::WorkspaceRemoved { .. } => ARCHIVE_WORKSPACE_REMOVED,
            Self::RenameUnfinished { .. } => ARCHIVE_RENAME_UNFINISHED,
            Self::RecordTooLarge { .. } => ARCHIVE_RECORD_TOO_LARGE,
            Self::VolumesInUse { .. } => ARCHIVE_VOLUMES_IN_USE,
            Self::Changed { .. } | Self::ExpiryChanged { .. } | Self::WorkspaceChanged { .. } => {
                ARCHIVE_CHANGED
            }
            Self::RestoreNotFound { .. } => RESTORE_NOT_FOUND,
            Self::RestoreUnfinished { .. } => RESTORE_UNFINISHED,
            Self::RestoreNameTaken { .. } => RESTORE_NAME_TAKEN,
            Self::BranchMoved { .. } => RESTORE_BRANCH_MOVED,
            Self::CommitMissing { .. } => RESTORE_COMMIT_MISSING,
            Self::RootFileChanged { .. } => RESTORE_ROOT_FILE_CHANGED,
            Self::IgnoredDamaged { .. } => RESTORE_IGNORED_DAMAGED,
            Self::IgnoredTaken { .. } => RESTORE_IGNORED_TAKEN,
            Self::HostHookMissing { .. } => RESTORE_HOST_HOOK_MISSING,
            Self::OriginRefused { .. } => ARCHIVE_ORIGIN_REFUSED,
            Self::RepositoryGone { .. } => REPOSITORY_NOT_FOUND,
        }
    }

    fn recovery(&self) -> Recovery {
        steps::steps(self).recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        steps::steps(self).alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        let name = |name| Field::new("name", name);
        match self {
            Self::NotFound { name: of }
            | Self::NameTaken { name: of, .. }
            | Self::Unfinished { name: of, .. }
            | Self::PinsGone { name: of, .. }
            | Self::WorkspaceRemoved { name: of }
            | Self::Changed { name: of, .. }
            | Self::ExpiryChanged { name: of }
            | Self::WorkspaceChanged { name: of, .. }
            | Self::RestoreNotFound { name: of }
            | Self::RestoreUnfinished { name: of, .. } => vec![name(of)],
            Self::SourceChanged {
                name: of,
                folder,
                differences,
                ..
            } => vec![
                name(of),
                Field::new("folder", folder),
                Field::new("differences", FieldValue::list(differences.iter())),
            ],
            Self::RestoreMirrorMissing {
                name: of,
                checkouts,
                ..
            } => vec![
                name(of),
                Field::new("mirrors", mirrors(checkouts)),
                Field::new("lost", lost(checkouts)),
            ],
            Self::MirrorMissing { folder, mirror, .. } => {
                vec![Field::new("folder", folder), Field::new("mirror", mirror)]
            }
            Self::Unkeepable {
                name: of, items, ..
            } => vec![
                name(of),
                Field::new(
                    "items",
                    FieldValue::list(items.iter().map(|item| item_line(item, items))),
                ),
            ],
            Self::InUse {
                name: of, reason, ..
            } => vec![name(of), Field::new("reason", reason)],
            Self::Unusable { folder, reason, .. } => {
                vec![Field::new("folder", folder), Field::new("reason", reason)]
            }
            Self::RenameUnfinished { name: of, other } => {
                vec![name(of), Field::new("other", other)]
            }
            Self::IgnoredDamaged {
                name: of, paths, ..
            }
            | Self::IgnoredTaken {
                name: of, paths, ..
            } => {
                vec![
                    name(of),
                    Field::new("paths", FieldValue::list(paths.iter())),
                ]
            }
            Self::RecordTooLarge {
                name: of,
                bytes,
                most,
                largest,
                ..
            } => {
                let mut fields = vec![
                    name(of),
                    Field::new("bytes", bytes.to_string()),
                    Field::new("most", most.to_string()),
                ];
                fields.extend(largest.iter().map(|largest| Field::new("largest", largest)));
                fields
            }
            Self::VolumesInUse {
                name: of,
                workspace,
                ..
            } => vec![name(of), Field::new("workspace", workspace)],
            Self::RestoreNameTaken { name: of, path, .. }
            | Self::RootFileChanged { name: of, path, .. } => {
                vec![name(of), Field::new("path", path)]
            }
            Self::BranchMoved {
                name: of,
                folder,
                branch,
                pinned,
                tip,
                ..
            } => vec![
                name(of),
                Field::new("folder", folder),
                Field::new("branch", branch),
                Field::new("pinned", pinned),
                Field::new("tip", tip),
            ],
            Self::CommitMissing {
                name: of,
                folder,
                commit,
                ..
            } => vec![
                name(of),
                Field::new("folder", folder),
                Field::new("commit", commit),
            ],
            Self::HostHookMissing { name: of, owner } => {
                vec![name(of), Field::new("owner", owner)]
            }
            Self::OriginRefused {
                name: of, folder, ..
            } => vec![name(of), Field::new("folder", folder)],
            Self::RepositoryGone { path, .. } => vec![Field::new("path", shown(path))],
        }
    }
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
