//! The sentence that each [`Error`] prints, and the text of a failure to lock
//! or fetch a mirror.

use std::fmt;

use super::ssh::ssh_host;
use super::texts::{archive_unfinished, fmt_busy, fmt_keychain, fmt_timed_out, host_mismatch};
use super::{Error, SshRefusal, origin, texts};
use crate::printable::{in_quotes, path_in_quotes, printable};

impl Error {
    /// Writes the text of a failure to lock or fetch a mirror.
    fn fmt_fetch(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OriginNoBranch { origin, .. } => write!(
                formatter,
                "the origin {} has no default branch, so a workspace has nothing to branch from",
                in_quotes(&origin.to_string())
            ),
            Self::MirrorBusy { mirror } => write!(
                formatter,
                "another mxv command holds the lock of the mirror {} and has not released it",
                path_in_quotes(mirror)
            ),
            Self::MirrorFetchFailed {
                origin,
                mirror,
                message,
                ..
            } => write!(
                formatter,
                "mxv could not fetch {} into the mirror {}{}",
                in_quotes(&origin.to_string()),
                path_in_quotes(mirror),
                origin::detail(message)
            ),
            Self::SshRefused {
                remote,
                login,
                refusal,
                message,
                ..
            } => {
                let host = ssh_host(login);
                let why = match refusal {
                    SshRefusal::AuthenticationFailed => {
                        "accepted none of the keys that ssh offered"
                    }
                    SshRefusal::HostKeyUnverified => {
                        "has a key that the known hosts file does not hold"
                    }
                    SshRefusal::HostKeyChanged => {
                        "has a key that differs from the one in the known hosts file"
                    }
                };
                write!(
                    formatter,
                    "ssh refused to fetch {}, because {} {why}{}",
                    in_quotes(&remote.to_string()),
                    in_quotes(host),
                    origin::detail(message)
                )
            }
            Self::RepositoryNotFound { .. }
            | Self::NoOrigin { .. }
            | Self::OriginRefused { .. }
            | Self::EmptyOrigin { .. }
            | Self::NoDefaultBranch { .. }
            | Self::ProgramMissing { .. }
            | Self::CommandFailed { .. }
            | Self::TimedOut { .. }
            | Self::StateUnreadable { .. }
            | Self::Unwritable { .. }
            | Self::CorruptRecord { .. }
            | Self::Inaccessible { .. }
            | Self::MismatchedRecord { .. }
            | Self::RecordMissing { .. }
            | Self::StateChanged { .. }
            | Self::TransitionRefused { .. }
            | Self::MismatchedCheckout { .. }
            | Self::WrongLock { .. }
            | Self::HostMismatch { .. }
            | Self::OtherHost { .. }
            | Self::HostDataTooLarge { .. }
            | Self::HostHookFailed { .. }
            | Self::HostFileUnkeepable { .. }
            | Self::HostFilesTooMany { .. }
            | Self::HostFileTooLarge { .. }
            | Self::HostFilesTooLarge { .. }
            | Self::ArchiveUnfinished { .. }
            | Self::NewerRecord { .. }
            | Self::ProcessUnstartable { .. }
            | Self::ProcessTable { .. }
            | Self::UnsupportedOs { .. }
            | Self::Busy { .. }
            | Self::GrantsBusy { .. }
            | Self::KeychainRefused { .. }
            | Self::DatedNamesTaken { .. }
            | Self::StoppedRestoreHoldsOtherFiles { .. }
            | Self::TemplateInvalid { .. }
            | Self::TemplateAmbiguous { .. }
            | Self::ManifestUntrusted { .. }
            | Self::NoFreePort { .. }
            | Self::DockerMissing { .. }
            | Self::DockerComposeMissing { .. }
            | Self::DockerNoAddressPool { .. }
            | Self::DockerUnavailable { .. }
            | Self::DockerFailed { .. }
            | Self::DockerForeign { .. }
            | Self::Phase { .. } => Ok(()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RepositoryNotFound { path } => write!(
                formatter,
                "{} is not a git repository with a working tree",
                path_in_quotes(path)
            ),
            Self::NoOrigin { repository } => write!(
                formatter,
                "the repository {} has no remote named origin",
                path_in_quotes(repository)
            ),
            Self::OriginRefused {
                repository,
                refusal,
            } => origin::fmt_refused(formatter, repository, *refusal),
            Self::EmptyOrigin { repository } => write!(
                formatter,
                "the origin of {} has no commits, so a workspace has nothing to branch from",
                path_in_quotes(repository)
            ),
            Self::NoDefaultBranch { repository } => write!(
                formatter,
                "the repository {} has no origin/HEAD, origin/main or origin/master to branch from",
                path_in_quotes(repository)
            ),
            Self::ProgramMissing { program, .. } => write!(formatter, "cannot start {program}"),
            Self::CommandFailed {
                operation,
                dir,
                code,
                message,
            } => texts::command_failed(formatter, operation, dir, *code, message),
            Self::TimedOut {
                operation,
                dir,
                deadline,
            } => fmt_timed_out(formatter, operation, dir, *deadline),
            Self::StateUnreadable { path, .. } => {
                write!(formatter, "cannot read {}", path_in_quotes(path))
            }
            Self::Unwritable { path, .. } => {
                write!(formatter, "cannot write {}", path_in_quotes(path))
            }
            Self::CorruptRecord { path, .. } => {
                write!(
                    formatter,
                    "the workspace record {} is corrupt",
                    path_in_quotes(path)
                )
            }
            Self::Inaccessible { path, source } => write!(
                formatter,
                "mxv cannot tell what is at {}: {source}",
                path_in_quotes(path)
            ),
            Self::MismatchedRecord { path, name } => write!(
                formatter,
                "the workspace record {} holds the name {name}, which its file name does not match",
                path_in_quotes(path),
                name = in_quotes(&name)
            ),
            Self::StateChanged { name } => write!(
                formatter,
                "the record of the workspace {name} changed state after this command read it, so mxv wrote nothing"
            ),
            Self::TransitionRefused { name, from, to } => write!(
                formatter,
                "mxv cannot move the workspace {name} from {from} to {to}, so it wrote nothing"
            ),
            Self::MismatchedCheckout { name, folder } => write!(
                formatter,
                "the checkout {folder} of the workspace {name} does not match the workspace's kind, so mxv wrote nothing",
                folder = in_quotes(&folder)
            ),
            Self::WrongLock { locked, acted_on } => write!(
                formatter,
                "the lock held is the lock of the workspace {locked}, not of {acted_on}, so mxv did nothing to {acted_on}"
            ),
            Self::HostMismatch {
                workspaces,
                archives,
            } => host_mismatch(formatter, workspaces, archives),
            Self::OtherHost { .. }
            | Self::HostDataTooLarge { .. }
            | Self::HostHookFailed { .. }
            | Self::HostFileUnkeepable { .. }
            | Self::HostFilesTooMany { .. }
            | Self::HostFileTooLarge { .. }
            | Self::HostFilesTooLarge { .. } => self.fmt_host(formatter),
            Self::ArchiveUnfinished { name, readable } => {
                archive_unfinished(formatter, name, *readable)
            }
            Self::RecordMissing { name } => write!(
                formatter,
                "the workspace {name} has no record, so mxv wrote none"
            ),
            Self::NewerRecord { path, version } => write!(
                formatter,
                "the workspace record {} has version {version}, which this version of multiverse cannot read",
                path_in_quotes(path)
            ),
            Self::ProcessUnstartable { process, source } => {
                write!(
                    formatter,
                    "cannot start the unit {}: {source}",
                    in_quotes(process)
                )
            }
            Self::ProcessTable { message } => {
                write!(
                    formatter,
                    "cannot read the process table: {}",
                    printable(message)
                )
            }
            Self::UnsupportedOs { message } => write!(
                formatter,
                "mxv cannot read this operating system's process table: {}",
                printable(message)
            ),
            Self::Busy { path } => fmt_busy(formatter, "lock", path),
            Self::GrantsBusy { path } => fmt_busy(formatter, "grant lock", path),
            Self::KeychainRefused { service, reason } => fmt_keychain(formatter, service, reason),
            Self::DatedNamesTaken { .. } | Self::StoppedRestoreHoldsOtherFiles { .. } => {
                self.fmt_repair(formatter)
            }
            Self::MirrorBusy { .. }
            | Self::MirrorFetchFailed { .. }
            | Self::SshRefused { .. }
            | Self::OriginNoBranch { .. } => self.fmt_fetch(formatter),
            Self::TemplateInvalid { .. }
            | Self::TemplateAmbiguous { .. }
            | Self::ManifestUntrusted { .. } => self.fmt_template(formatter),
            Self::NoFreePort { source } => {
                write!(formatter, "cannot find a free port: {source}")
            }
            Self::DockerMissing { .. }
            | Self::DockerComposeMissing { .. }
            | Self::DockerNoAddressPool { .. }
            | Self::DockerUnavailable { .. }
            | Self::DockerFailed { .. }
            | Self::DockerForeign { .. } => self.fmt_docker(formatter),
            // This message says by itself what docker may still do.
            Self::Phase { code, message } if *code == super::STOP_CREATING => {
                formatter.write_str(message)
            }
            Self::Phase { code, message } => {
                write!(
                    formatter,
                    "phase failed with {code}: {}",
                    printable(message)
                )
            }
        }
    }
}
