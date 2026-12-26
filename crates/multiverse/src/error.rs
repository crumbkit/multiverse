//! The technical failures of workspace operations: a program that cannot
//! run, a file that cannot be read or written, or a record that cannot be
//! understood. The outcomes that the domain expects, such as a taken name
//! or a checkout with changes, are variants of each operation's outcome
//! instead.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crate::repo_url::{RepoUrl, RepoUrlError};

mod archive_message;
mod docker;
mod message;
mod origin;
mod phase;
mod source;
mod ssh;
#[cfg(test)]
mod tests;
mod texts;

pub use self::{phase::STOP_CREATING, ssh::SshRefusal};

/// A technical failure of a workspace operation.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The path given as a repository does not exist, or is not inside a
    /// git repository with a working tree.
    RepositoryNotFound {
        /// The path as the caller gave it.
        path: PathBuf,
    },
    /// The repository has no remote named `origin`.
    NoOrigin {
        /// The repository's top-level directory.
        repository: PathBuf,
    },
    /// The URL of the repository's `origin` is one that mxv does not fetch
    /// from, such as one with a query, so mxv made nothing.
    OriginRefused {
        /// The repository's top-level directory.
        repository: PathBuf,
        /// Why the URL is refused.
        refusal: RepoUrlError,
    },
    /// The repository's copy of `origin` holds no branch, which is the case
    /// for a new `origin` that has no commits yet.
    EmptyOrigin {
        /// The repository's top-level directory.
        repository: PathBuf,
    },
    /// The repository's copy of `origin` holds branches, but no
    /// `origin/HEAD`, `origin/main` or `origin/master` to branch from.
    NoDefaultBranch {
        /// The repository's top-level directory.
        repository: PathBuf,
    },
    /// An origin that the person named in place of a repository has no
    /// default branch to start a checkout from, as an origin without
    /// commits has.
    OriginNoBranch {
        /// The origin's URL, which holds no password.
        origin: Box<RepoUrl>,
        /// The mirror's directory.
        mirror: PathBuf,
    },
    /// The version-control program could not start, such as when `git` is
    /// not on `PATH`.
    ProgramMissing {
        /// The program's name.
        program: &'static str,
        /// Why it could not start.
        source: io::Error,
    },
    /// A version-control command exited with a failure.
    CommandFailed {
        /// What the command was doing, such as `fetch origin`.
        operation: &'static str,
        /// The directory the command ran in.
        dir: PathBuf,
        /// The command's exit code, or `None` when a signal ended it.
        code: Option<i32>,
        /// The last line of git's standard error, or mxv's sentence after a contact with an origin.
        message: String,
    },
    /// A version-control command did not end before its deadline, so the
    /// operation stopped it.
    TimedOut {
        /// What the command was doing.
        operation: &'static str,
        /// The directory the command ran in.
        dir: PathBuf,
        /// The deadline that the command missed.
        deadline: Duration,
    },
    /// A file or directory of the state store cannot be read.
    StateUnreadable {
        /// The path of the file or directory.
        path: PathBuf,
        /// Why it cannot be read.
        source: io::Error,
    },
    /// A file or directory of the state store, or of a workspace, cannot be
    /// written or removed.
    Unwritable {
        /// The path of the file or directory.
        path: PathBuf,
        /// Why it cannot be written.
        source: io::Error,
    },
    /// A workspace record is not valid JSON of the record's form.
    CorruptRecord {
        /// The path of the record.
        path: PathBuf,
        /// What is wrong with it.
        source: serde_json::Error,
    },
    /// mxv cannot tell what is at a path, such as when a parent directory
    /// cannot be searched.
    Inaccessible {
        /// The path.
        path: PathBuf,
        /// The error of the lookup.
        source: io::Error,
    },
    /// A workspace record holds a name other than the one its file is
    /// named for, such as on a file system that ignores case.
    MismatchedRecord {
        /// The path of the record.
        path: PathBuf,
        /// The name that the record holds.
        name: String,
    },
    /// [`crate::Store::update`] or [`crate::Runs::stable_id`] found no
    /// record of the workspace, such as when another command archived or
    /// removed the workspace after this one read its record or while it
    /// waited for the workspace's lock, so it wrote nothing.
    RecordMissing {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
    },
    /// [`crate::Store::update`] or [`crate::Store::advance`] found the
    /// workspace's record in another state than the one the command read,
    /// such as when `mxv new` finished it meanwhile, so it wrote nothing.
    StateChanged {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
    },
    /// [`crate::Store::advance`] was asked for a move between two states
    /// that no workspace makes, so it wrote nothing. No command asks for
    /// one, so this is a defect of mxv.
    TransitionRefused {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The state that the record holds.
        from: crate::record::WorkspaceState,
        /// The state that the caller asked for.
        to: crate::record::WorkspaceState,
    },
    /// [`crate::Store::create`], [`crate::Store::update`],
    /// [`crate::Store::advance`] or [`crate::Store::repoint`] was given a
    /// workspace whose checkout is not made the way its kind says: a clone
    /// without a mirror, or a worktree with one. It wrote nothing, because
    /// the store reads such a record as corrupt. No command builds one, so
    /// this is a defect of mxv.
    MismatchedCheckout {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The folder of the first checkout that does not match.
        folder: String,
    },
    /// A method that acts on the workspace `acted_on` was given the lock of
    /// the workspace `locked`. It did nothing. No command passes such a
    /// lock, so this is a defect of mxv.
    WrongLock {
        /// The name of the workspace that the lock holds.
        locked: crate::name::WorkspaceName,
        /// The name of the workspace that the method acts on.
        acted_on: crate::name::WorkspaceName,
    },
    /// A method of [`crate::Workspaces`] was given an [`crate::Archives`]
    /// of another host profile than its own, so the two would write and
    /// read archive references, folders and commits under different names.
    /// The method did nothing. mxv gives both [`crate::Host::mxv`], so
    /// this is a defect of the program that paired them.
    HostMismatch {
        /// The name of the host of the workspaces.
        workspaces: crate::host::HostName,
        /// The name of the host of the archives.
        archives: crate::host::HostName,
    },
    /// The workspace or the archive belongs to another host profile than
    /// the one that the [`crate::Workspaces`] or [`crate::Archives`] run
    /// under, as its [`crate::HostData::profile`] says, so only that host
    /// changes it. Nothing was written.
    OtherHost {
        /// The workspace's name.
        workspace: crate::name::WorkspaceName,
        /// The name of the host profile that owns it.
        owner: crate::host::HostName,
    },
    /// The host data given for a workspace holds more than
    /// [`crate::MOST_HOST_VALUES`] values or more than
    /// [`crate::MOST_HOST_DATA_BYTES`] bytes of JSON. Nothing was written.
    HostDataTooLarge {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The number of values.
        values: usize,
        /// The bytes of the data as JSON.
        bytes: usize,
    },
    /// The [`crate::ArchiveHook::save`] of the archive's host failed. The
    /// archive stopped before it moved any checkout, so the workspace is
    /// whole and the next archive calls the hook again.
    HostHookFailed {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The hook's message.
        message: String,
    },
    /// The host's hook wrote something that an archive cannot keep: a
    /// symbolic link, a socket, a device or a name that is not UTF-8. The
    /// archive stopped before it moved any checkout.
    HostFileUnkeepable {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The entry, relative to the directory that the hook wrote into.
        path: String,
    },
    /// The host's hook wrote more than [`crate::MOST_HOST_FILES`] files.
    /// The archive stopped before it moved any checkout.
    HostFilesTooMany {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The number of files, counted up to one past the limit.
        count: usize,
    },
    /// The host's hook wrote a file larger than
    /// [`crate::ARCHIVE_MAX_FILE`]. The archive stopped before it moved any
    /// checkout.
    HostFileTooLarge {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The file, relative to the directory that the hook wrote into.
        path: String,
        /// Its size in bytes.
        bytes: u64,
    },
    /// The host's hook wrote more than [`crate::MOST_HOST_FILE_BYTES`] bytes
    /// in all. The archive stopped before it moved any checkout.
    HostFilesTooLarge {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// The bytes counted, up to the file that passed the limit.
        bytes: u64,
    },
    /// The workspace's record holds no stable id, and the archive record of
    /// its name is an unfinished archive of an older multiverse without
    /// one, or cannot be read, so mxv gives the workspace no id and cannot
    /// name its containers. It started nothing.
    ArchiveUnfinished {
        /// The workspace's name.
        name: crate::name::WorkspaceName,
        /// Whether the archive record can be read. `mxv archive` resumes
        /// a readable one; an unreadable one needs `mxv remove` or a
        /// person who moves the archive's directory.
        readable: bool,
    },
    /// A workspace record was written by a newer version of multiverse.
    NewerRecord {
        /// The path of the record.
        path: PathBuf,
        /// The record's version.
        version: u32,
    },
    /// An app's process could not start, such as when its `cwd` does not
    /// exist.
    ProcessUnstartable {
        /// The process's name in the manifest.
        process: String,
        /// Why it could not start.
        source: io::Error,
    },
    /// The process table could not be read, which `ps` reads to tell a
    /// running process from a reused process id.
    ProcessTable {
        /// What went wrong.
        message: String,
    },
    /// The operating system answered a process-table call with a struct
    /// of another size than the one mxv reads, so mxv cannot read it.
    UnsupportedOs {
        /// The call and the sizes.
        message: String,
    },
    /// Another mxv command holds the lock of a workspace, or of port
    /// allocation, for longer than [`crate::LOCK_WAIT`] by default.
    Busy {
        /// The lock file.
        path: PathBuf,
    },
    /// Another mxv command holds the lock of a repository's grant file,
    /// such as one that grants the permissions of the same repository's
    /// units, for all of the lock wait, so the grant wrote nothing.
    GrantsBusy {
        /// The grant file's lock file.
        path: PathBuf,
    },
    /// The Keychain refused to delete the generated and saved secrets of a
    /// workspace that `mxv remove` deletes, such as when it is locked or
    /// the person refused its prompt, so the removal kept the workspace's
    /// record. Some of the secrets may be gone, and running the removal
    /// again deletes the rest.
    KeychainRefused {
        /// The Keychain service that holds the secrets, such as
        /// `starmap.mxv-<id>`.
        service: String,
        /// The Keychain's reason, which holds no value.
        reason: String,
    },
    /// Every dated name that a repair tries for an older archive, from
    /// `NAME-<date>` to `NAME-<date>-<most>`, is taken by a workspace, an
    /// archive or a directory, so the repair changed nothing.
    DatedNamesTaken {
        /// The archive's name.
        name: crate::name::WorkspaceName,
        /// The last dated name that the repair tried.
        last: String,
    },
    /// A restore that stopped made the workspace's directory, and a symbolic
    /// link is at its path now, or it holds entries that the restore's mark
    /// does not account for, such as files that the person put there
    /// afterwards. mxv deleted nothing, and the archive keeps its mark.
    StoppedRestoreHoldsOtherFiles {
        /// The archive's name.
        name: crate::name::WorkspaceName,
        /// The workspace's directory.
        path: PathBuf,
        /// What the restore did not make: the link, or each entry.
        found: crate::archive::OtherFiles,
    },
    /// Another mxv command holds the lock of a mirror, such as a
    /// `mxv new` that still fetches it, for longer than the wait.
    MirrorBusy {
        /// The mirror's directory.
        mirror: PathBuf,
    },
    /// The fetch of a mirror from its origin failed, such as when the
    /// origin does not answer or refuses the person's credentials.
    MirrorFetchFailed {
        /// The origin's URL, which holds no password.
        origin: Box<RepoUrl>,
        /// The mirror's directory.
        mirror: PathBuf,
        /// mxv's sentence about why the fetch failed, which holds no text of git or ssh.
        message: String,
        /// Whether mxv removed a refused address from the mirror's record, so a rerun fetches.
        record_removed: bool,
    },
    /// ssh refused to connect to the host of an SSH origin, at once and
    /// without asking a question. mxv makes ssh refuse where it would have
    /// asked for a passphrase or about a host key, so a fetch never waits on
    /// a person who may not be there.
    SshRefused {
        /// The origin's URL, with its user name and without a password.
        remote: Box<RepoUrl>,
        /// Where ssh logs in: `user@host` when the URL names a user, and
        /// `host` otherwise, with the host name in lower case and without
        /// a port. [`Error::ssh_host`] returns the host alone.
        login: String,
        /// The port that the URL names, when it is not 22.
        port: Option<u16>,
        /// Why ssh refused.
        refusal: SshRefusal,
        /// The fixed line that mxv prints for the refusal, never ssh's own text.
        message: String,
    },
    /// A template of workspace manifests cannot be used, such as one that
    /// is not valid TOML, has no valid `[template]` table, or is not a
    /// valid manifest once that table is removed.
    TemplateInvalid {
        /// The template's file.
        path: PathBuf,
        /// What is wrong, in a sentence.
        message: String,
    },
    /// More than one template lists the origin of the repository, so mxv
    /// cannot tell which one to copy.
    TemplateAmbiguous {
        /// The origin's URL, without credentials.
        origin: String,
        /// The templates that list it, in name order.
        templates: Vec<PathBuf>,
    },
    /// A file that `--manifest` names could have been written by a
    /// repository or an agent, because it lies inside a git work tree or
    /// under the root of the workspaces, so mxv does not trust it as a
    /// workspace manifest.
    ManifestUntrusted {
        /// The file, as the person named it.
        path: PathBuf,
        /// Where it lies, in a clause, such as `it lies inside the git work
        /// tree /home/someone/app`.
        reason: String,
    },
    /// Every port of the port range is held by a workspace or taken.
    NoFreePort {
        /// Which range was searched.
        source: io::Error,
    },
    /// The manifest declares containers, and no `docker` program is on
    /// `PATH`.
    DockerMissing {
        /// Why the program could not start.
        source: io::Error,
    },
    /// The `docker` program runs, and its `compose` plugin, which starts
    /// the containers, is not installed.
    DockerComposeMissing {
        /// docker's own line when docker printed one, and otherwise the whole
        /// sentence of phase or mxv that says what failed.
        message: String,
        /// The line that docker printed for its own error, which
        /// `message` then also holds, or `None`. Without it, `message` is
        /// the whole sentence of phase or mxv, which the error prints alone.
        docker_line: Option<String>,
    },
    /// docker has no free address pool for a network, so it cannot
    /// connect a container.
    DockerNoAddressPool {
        /// docker's own line when docker printed one, and otherwise the whole
        /// sentence of phase or mxv that says what failed.
        message: String,
        /// The line that docker printed for its own error, which
        /// `message` then also holds, or `None`. Without it, `message` is
        /// the whole sentence of phase or mxv, which the error prints alone.
        docker_line: Option<String>,
    },
    /// The `docker` program runs, and its daemon does not answer.
    DockerUnavailable {
        /// docker's own line when docker printed one, and otherwise the whole
        /// sentence of phase or mxv that says what failed.
        message: String,
        /// The line that docker printed for its own error, which
        /// `message` then also holds, or `None`. Without it, `message` is
        /// the whole sentence of phase or mxv, which the error prints alone.
        docker_line: Option<String>,
    },
    /// A docker command failed or missed its deadline.
    DockerFailed {
        /// The docker command, such as `run`.
        operation: String,
        /// The compose service of the container that the command worked
        /// on, which is the name of its process in the manifest, such as
        /// `server`, when it worked on one. It is never a container's id
        /// or Docker name.
        container: Option<String>,
        /// docker's own line when docker printed one, and otherwise the whole
        /// sentence of phase or mxv that says what failed.
        message: String,
        /// The line that docker printed for its own error, which
        /// `message` then also holds, or `None`. Without it, `message` is
        /// the whole sentence of phase or mxv, which the error prints alone.
        docker_line: Option<String>,
    },
    /// A docker container or volume has a name of mxv's, or is one that
    /// mxv recorded, and its labels do not name this store, workspace and
    /// object, so mxv leaves it alone.
    DockerForeign {
        /// `container` or `volume`.
        kind: &'static str,
        /// The object's docker name.
        name: String,
    },
    /// phase could not start, stop or report the workspace's app, for a
    /// reason that no other variant names, such as a keeper that gave no
    /// handshake.
    Phase {
        /// phase's stable code, such as `phase::keeper::unstartable`.
        code: &'static str,
        /// phase's message, which holds no environment value.
        message: String,
    },
}
