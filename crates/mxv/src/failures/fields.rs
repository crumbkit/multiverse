//! The code of each [`MxvFailure`], and the fields that it puts in its
//! document.

use crumbkit::{Code, Failure, Field, FieldValue, Recovery};
use multiverse::{Error, SshRefusal, Unread};

use super::codes::{
    BRANCH_EXISTS, CHECKOUT_INCOMPLETE, CHECKOUT_INVALID_NAME, CHECKOUT_LOCKED,
    CHECKOUT_NAME_TAKEN, CHECKOUT_NOT_FOUND, CHECKOUT_RESUME_BLOCKED, CHECKOUT_STASHES,
    CHECKOUT_UNOWNED, CHECKOUT_UNPUSHED_COMMITS, CHECKOUT_UNREACHABLE_COMMITS, CONFIG_INVALID,
    CONFIG_NO_LIMIT, CONFIG_UNREADABLE, DIRECTORY_TAKEN, DOCKER_ADDRESS_POOLS_EXHAUSTED,
    DOCKER_COMPOSE_MISSING, DOCKER_FAILED, DOCKER_FOREIGN_OBJECT, DOCKER_NOT_FOUND,
    DOCKER_UNAVAILABLE, ENVIRONMENT_NO_DIRECTORY, ENVIRONMENT_RELATIVE_ROOT, FILE_UNWRITABLE,
    GIT_FAILED, GIT_NOT_FOUND, GIT_TIMED_OUT, GRANTS_BUSY, KEYCHAIN_REFUSED, MANIFEST_NEEDED,
    MANIFEST_UNTRUSTED, MIRROR_FETCH_FAILED, MIRROR_LOCKED, ORIGIN_NO_DEFAULT_BRANCH,
    ORIGIN_REFUSED, PATH_INACCESSIBLE, PHASE_FAILED, PORT_EXHAUSTED, PROCESS_TABLE_UNREADABLE,
    PROCESS_UNSTARTABLE, PROCESS_UNSUPPORTED_OS, RECORD_CORRUPT, RECORD_MISMATCHED, RECORD_NEWER,
    RECORD_UNREADABLE, REMOVE_IN_USE, REPAIR_CHANGED, REPAIR_NAMES_TAKEN, REPOSITORY_EMPTY_ORIGIN,
    REPOSITORY_NO_DEFAULT_BRANCH, REPOSITORY_NO_ORIGIN, REPOSITORY_NOT_FOUND,
    REPOSITORY_ORIGIN_REFUSED, RESTORE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES,
    SSH_AUTHENTICATION_FAILED, SSH_HOST_KEY_CHANGED, SSH_HOST_KEY_UNVERIFIED, TEMPLATE_AMBIGUOUS,
    TEMPLATE_INVALID, WORKSPACE_ARCHIVE_UNFINISHED, WORKSPACE_BAD_NAME, WORKSPACE_BUSY,
    WORKSPACE_CHANGED, WORKSPACE_CREATING, WORKSPACE_DIRTY, WORKSPACE_EXISTS,
    WORKSPACE_HOST_MISMATCH, WORKSPACE_IGNORED_FILES, WORKSPACE_MISMATCHED_CHECKOUT,
    WORKSPACE_NOT_FOUND, WORKSPACE_OTHER_HOST, WORKSPACE_STATE_CHANGED,
    WORKSPACE_TRANSITION_REFUSED, WORKSPACE_WORKTREE_KIND, WORKSPACE_WRONG_LOCK,
};
use super::library_fields::library_fields;
use super::steps::steps;
use super::{MxvFailure, shown};
use crate::needed::NEEDS_UNREACHABLE;

impl Failure for MxvFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::NotFound { .. } | Self::Replaced { .. } => WORKSPACE_NOT_FOUND,
            Self::Creating { .. } => WORKSPACE_CREATING,
            Self::Exists { .. } => WORKSPACE_EXISTS,
            Self::BadName { .. } => WORKSPACE_BAD_NAME,
            Self::Dirty { .. } => WORKSPACE_DIRTY,
            Self::IgnoredFiles { .. } | Self::ManifestDisposable { .. } => WORKSPACE_IGNORED_FILES,
            Self::Changed { .. } => WORKSPACE_CHANGED,
            Self::RemoveInUse { .. } => REMOVE_IN_USE,
            Self::RepairChanged { .. } => REPAIR_CHANGED,
            Self::RestoreChanged { .. } => RESTORE_CHANGED,
            Self::StrayCommits { .. } => CHECKOUT_UNREACHABLE_COMMITS,
            Self::Unpushed { .. } => CHECKOUT_UNPUSHED_COMMITS,
            Self::Stashed { .. } => CHECKOUT_STASHES,
            Self::Locked { .. } => CHECKOUT_LOCKED,
            Self::DirectoryTaken { .. } => DIRECTORY_TAKEN,
            Self::Unowned { .. } => CHECKOUT_UNOWNED,
            Self::BranchExists { .. } => BRANCH_EXISTS,
            Self::FolderTaken { .. } => CHECKOUT_NAME_TAKEN,
            Self::BadFolder { .. } | Self::ExistingFolderInvalid { .. } => CHECKOUT_INVALID_NAME,
            Self::OriginRefused { .. } => ORIGIN_REFUSED,
            Self::CheckoutNotFound { .. } => CHECKOUT_NOT_FOUND,
            Self::Worktrees { .. } => WORKSPACE_WORKTREE_KIND,
            Self::ManifestNeeded { .. } => MANIFEST_NEEDED,
            Self::Incomplete { .. } => CHECKOUT_INCOMPLETE,
            Self::ResumeBlocked { .. } => CHECKOUT_RESUME_BLOCKED,
            Self::NoHome => ENVIRONMENT_NO_DIRECTORY,
            Self::RelativeRoot { .. } => ENVIRONMENT_RELATIVE_ROOT,
            Self::BadConfig { .. } => CONFIG_INVALID,
            Self::ConfigUnreadable { .. } => CONFIG_UNREADABLE,
            Self::NoLimit { .. } => CONFIG_NO_LIMIT,
            Self::PartlyCleaned { .. } => FILE_UNWRITABLE,
            Self::Library(error) => match error {
                Error::RepositoryNotFound { .. } => REPOSITORY_NOT_FOUND,
                Error::NoOrigin { .. } => REPOSITORY_NO_ORIGIN,
                Error::OriginRefused { .. } => REPOSITORY_ORIGIN_REFUSED,
                Error::EmptyOrigin { .. } => REPOSITORY_EMPTY_ORIGIN,
                Error::NoDefaultBranch { .. } => REPOSITORY_NO_DEFAULT_BRANCH,
                Error::OriginNoBranch { .. } => ORIGIN_NO_DEFAULT_BRANCH,
                Error::AddressUnknown { .. } => NEEDS_UNREACHABLE,
                Error::ProgramMissing { .. } => GIT_NOT_FOUND,
                Error::CommandFailed { .. } => GIT_FAILED,
                Error::TimedOut { .. } => GIT_TIMED_OUT,
                Error::StateUnreadable { .. } => RECORD_UNREADABLE,
                Error::CorruptRecord { .. } => RECORD_CORRUPT,
                Error::NewerRecord { .. } => RECORD_NEWER,
                Error::MismatchedRecord { .. } => RECORD_MISMATCHED,
                Error::ProcessUnstartable { .. } => PROCESS_UNSTARTABLE,
                Error::ProcessTable { .. } => PROCESS_TABLE_UNREADABLE,
                Error::UnsupportedOs { .. } => PROCESS_UNSUPPORTED_OS,
                Error::NoFreePort { .. } => PORT_EXHAUSTED,
                Error::Busy { .. } => WORKSPACE_BUSY,
                Error::GrantsBusy { .. } => GRANTS_BUSY,
                Error::KeychainRefused { .. } => KEYCHAIN_REFUSED,
                Error::StateChanged { .. } => WORKSPACE_STATE_CHANGED,
                Error::TransitionRefused { .. } => WORKSPACE_TRANSITION_REFUSED,
                Error::MismatchedCheckout { .. } => WORKSPACE_MISMATCHED_CHECKOUT,
                Error::WrongLock { .. } => WORKSPACE_WRONG_LOCK,
                Error::HostMismatch { .. } => WORKSPACE_HOST_MISMATCH,
                Error::OtherHost { .. } => WORKSPACE_OTHER_HOST,
                Error::ArchiveUnfinished { .. } => WORKSPACE_ARCHIVE_UNFINISHED,
                Error::DatedNamesTaken { .. } => REPAIR_NAMES_TAKEN,
                Error::StoppedRestoreHoldsOtherFiles { .. } => RESTORE_STOPPED_HOLDS_OTHER_FILES,
                Error::MirrorBusy { .. } => MIRROR_LOCKED,
                Error::MirrorFetchFailed { .. } => MIRROR_FETCH_FAILED,
                Error::SshRefused { refusal, .. } => match refusal {
                    SshRefusal::AuthenticationFailed => SSH_AUTHENTICATION_FAILED,
                    SshRefusal::HostKeyUnverified => SSH_HOST_KEY_UNVERIFIED,
                    SshRefusal::HostKeyChanged => SSH_HOST_KEY_CHANGED,
                },
                Error::TemplateInvalid { .. } => TEMPLATE_INVALID,
                Error::TemplateAmbiguous { .. } => TEMPLATE_AMBIGUOUS,
                Error::ManifestUntrusted { .. } => MANIFEST_UNTRUSTED,
                Error::Inaccessible { .. } => PATH_INACCESSIBLE,
                Error::DockerMissing { .. } => DOCKER_NOT_FOUND,
                Error::DockerComposeMissing { .. } => DOCKER_COMPOSE_MISSING,
                Error::DockerNoAddressPool { .. } => DOCKER_ADDRESS_POOLS_EXHAUSTED,
                Error::DockerUnavailable { .. } => DOCKER_UNAVAILABLE,
                Error::DockerFailed { .. } => DOCKER_FAILED,
                Error::DockerForeign { .. } => DOCKER_FOREIGN_OBJECT,
                Error::Phase { .. } => PHASE_FAILED,
                // The library marks its error non-exhaustive, so a variant
                // that a later version adds reads as a failed write until
                // mxv gives it a code of its own.
                Error::Unwritable { .. }
                | Error::RecordMissing { .. }
                | Error::HostDataTooLarge { .. }
                | Error::HostHookFailed { .. }
                | Error::HostFileUnkeepable { .. }
                | Error::HostFilesTooMany { .. }
                | Error::HostFileTooLarge { .. }
                | Error::HostFilesTooLarge { .. } => FILE_UNWRITABLE,
                _ => FILE_UNWRITABLE,
            },
        }
    }

    fn recovery(&self) -> Recovery {
        steps(self).recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        steps(self).alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::NotFound { name }
            | Self::Creating { name }
            | Self::Exists { name }
            | Self::BadName { name, .. }
            | Self::Changed { name }
            | Self::RepairChanged { name }
            | Self::RestoreChanged { name, .. } => {
                vec![Field::new("name", name)]
            }
            Self::Replaced { name, id } => vec![Field::new("name", name), Field::new("id", id)],
            Self::Dirty { name, changes, .. } => vec![
                Field::new("name", name),
                Field::new("changes", FieldValue::list(changes.iter())),
            ],
            Self::RemoveInUse { name, reason, .. } => {
                vec![Field::new("name", name), Field::new("reason", reason)]
            }
            Self::ManifestDisposable { name, paths, .. } => vec![
                Field::new("name", name),
                Field::new("paths", FieldValue::list(paths.iter())),
            ],
            Self::IgnoredFiles {
                name,
                paths,
                warnings,
                ..
            } => {
                let mut fields = vec![
                    Field::new("name", name),
                    Field::new("paths", FieldValue::list(paths.iter())),
                ];
                if !warnings.is_empty() {
                    fields.push(Field::new("warnings", FieldValue::list(warnings.iter())));
                }
                fields
            }
            Self::Locked {
                name,
                repository,
                path,
                reason,
                ..
            } => vec![
                Field::new("name", name),
                Field::new("repository", shown(repository)),
                Field::new("path", shown(path)),
                Field::new("reason", reason),
            ],
            Self::StrayCommits {
                name,
                path,
                commits,
                ..
            } => vec![
                Field::new("name", name),
                Field::new("path", shown(path)),
                Field::new("commits", *commits),
            ],
            Self::Unpushed {
                name, path, work, ..
            } => {
                let mut fields = vec![
                    Field::new("name", name),
                    Field::new("path", shown(path)),
                    Field::new("commits", work.commits),
                ];
                if !work.worktrees.is_empty() {
                    let worktrees = FieldValue::list(work.worktrees.iter());
                    fields.push(Field::new("worktrees", worktrees));
                }
                if work.unread.iter().any(Unread::is_submodule) {
                    fields.push(Field::new("unread_submodule", true));
                }
                if !work.unread.iter().all(Unread::is_submodule) {
                    fields.push(Field::new("unread_repository", true));
                }
                if let Some(age) = &work.fetched_ago {
                    fields.push(Field::new("fetched_ago", age.to_string()));
                }
                fields
            }
            Self::Stashed {
                name,
                path,
                stashes,
                ..
            } => vec![
                Field::new("name", name),
                Field::new("path", shown(path)),
                Field::new("stashes", *stashes),
            ],
            Self::DirectoryTaken { path } => vec![Field::new("path", shown(path))],
            Self::Unowned { name, path } => {
                vec![Field::new("name", name), Field::new("path", shown(path))]
            }
            Self::BranchExists { repository, branch } => vec![
                Field::new("repository", shown(repository)),
                Field::new("branch", branch),
            ],
            Self::FolderTaken { repository, folder } => vec![
                Field::new("repository", shown(repository)),
                Field::new("folder", folder),
            ],
            Self::BadFolder { folder, reason } => {
                vec![Field::new("folder", folder), Field::new("reason", reason)]
            }
            Self::OriginRefused { .. } => Vec::new(),
            Self::CheckoutNotFound {
                name,
                checkout,
                checkouts,
            } => vec![
                Field::new("name", name),
                Field::new("checkout", checkout),
                Field::new("checkouts", FieldValue::list(checkouts.iter())),
            ],
            Self::Worktrees { name } => vec![Field::new("name", name)],
            Self::ManifestNeeded { .. }
            | Self::Incomplete { .. }
            | Self::ExistingFolderInvalid { .. }
            | Self::ResumeBlocked { .. } => add_fields(self),
            Self::NoHome => Vec::new(),
            Self::RelativeRoot { value } => vec![Field::new("value", shown(value))],
            Self::BadConfig { path, line, .. } => {
                let mut fields = vec![Field::new("path", shown(path))];
                if let Some(line) = line {
                    fields.push(Field::new("line", *line));
                }
                fields
            }
            Self::ConfigUnreadable { path, .. } | Self::NoLimit { path, .. } => {
                vec![Field::new("path", shown(path))]
            }
            Self::PartlyCleaned {
                name,
                path,
                deleted,
                failed,
                freed,
            } => vec![
                Field::new("name", name),
                Field::new("path", shown(path)),
                Field::new("deleted", FieldValue::list(deleted.iter())),
                Field::new("failed", FieldValue::list(failed.iter())),
                Field::new("freed", *freed),
            ],
            Self::Library(error) => library_fields(error),
        }
    }
}

/// Returns the fields of a failure of `mxv add` that leaves the workspace
/// as it was: a workspace manifest that it needs, an invalid folder of the
/// existing checkout, or an unfinished checkout.
fn add_fields(failure: &MxvFailure) -> Vec<Field<'_>> {
    match failure {
        MxvFailure::ManifestNeeded {
            name,
            manifest,
            folder,
            ..
        } => vec![
            Field::new("name", name),
            Field::new("manifest", shown(manifest)),
            Field::new("folder", folder),
        ],
        MxvFailure::Incomplete {
            name,
            folder,
            repository,
            ..
        } => vec![
            Field::new("name", name),
            Field::new("folder", folder),
            Field::new("repository", shown(repository)),
        ],
        MxvFailure::ExistingFolderInvalid {
            name,
            folder,
            reason,
        } => vec![
            Field::new("name", name),
            Field::new("folder", folder),
            Field::new("reason", reason),
        ],
        MxvFailure::ResumeBlocked { name, path, reason } => vec![
            Field::new("name", name),
            Field::new("path", shown(path)),
            Field::new("reason", reason),
        ],
        MxvFailure::NotFound { .. }
        | MxvFailure::Replaced { .. }
        | MxvFailure::Creating { .. }
        | MxvFailure::Exists { .. }
        | MxvFailure::BadName { .. }
        | MxvFailure::Dirty { .. }
        | MxvFailure::IgnoredFiles { .. }
        | MxvFailure::ManifestDisposable { .. }
        | MxvFailure::Changed { .. }
        | MxvFailure::RemoveInUse { .. }
        | MxvFailure::RepairChanged { .. }
        | MxvFailure::RestoreChanged { .. }
        | MxvFailure::StrayCommits { .. }
        | MxvFailure::Unpushed { .. }
        | MxvFailure::Stashed { .. }
        | MxvFailure::Locked { .. }
        | MxvFailure::DirectoryTaken { .. }
        | MxvFailure::Unowned { .. }
        | MxvFailure::BranchExists { .. }
        | MxvFailure::FolderTaken { .. }
        | MxvFailure::BadFolder { .. }
        | MxvFailure::OriginRefused { .. }
        | MxvFailure::CheckoutNotFound { .. }
        | MxvFailure::Worktrees { .. }
        | MxvFailure::NoHome
        | MxvFailure::RelativeRoot { .. }
        | MxvFailure::BadConfig { .. }
        | MxvFailure::ConfigUnreadable { .. }
        | MxvFailure::NoLimit { .. }
        | MxvFailure::PartlyCleaned { .. }
        | MxvFailure::Library(_) => Vec::new(),
    }
}
