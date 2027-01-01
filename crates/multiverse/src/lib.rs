//! multiverse creates task workspaces that span several git repositories.
//!
//! A workspace holds one checkout for each repository, branched from the
//! freshly fetched default branch of its `origin`, an `AGENTS.md` that
//! tells an agent how to work there, and a record in a [`Store`]. The `mxv`
//! command is built on this library.
//!
//! [`Workspaces`] holds the operations. It makes checkouts through a
//! [`Backend`], and [`Git`] is the one backend. With
//! [`Workspaces::with_mirrors`], each checkout is a `git clone --shared` of
//! a bare mirror of the repository's origin, with a `.git` of its own, so
//! nothing in a workspace can change the person's repository or another
//! workspace. A workspace that an earlier version made holds git worktrees
//! of the person's repository, and its record's [`WorkspaceKind`] says so.
//! A workspace named `reading-list` with a checkout of the repository
//! `app` lives at `<root>/reading-list/app`, with its `AGENTS.md` at
//! `<root>/reading-list/AGENTS.md`, outside the checkout.
//!
//! The library reads no environment variable. Its caller passes the root
//! directory of the workspaces and the directory of the store.

mod address;
mod archive;
mod backend;
mod braces;
mod branch_name;
pub mod canonical;
mod clock;
mod clone;
mod disk;
mod disposable;
mod error;
mod file_schema;
mod folded;
pub mod forward;
mod git;
pub mod health;
mod host;
pub mod host_binary;
mod lifecycle;
mod lookup;
mod manifest;
mod marker;
mod masks;
mod merged;
mod mirror;
mod name;
pub mod needs;
mod overlap;
mod paths;
mod phase_plan;
mod ports;
mod preflight;
mod printable;
mod printed;
mod process;
mod provision;
mod proxy;
mod record;
mod redacted;
mod repo_url;
mod runs;
mod service;
mod store;
mod template;
pub mod unit_variables;
mod workspaces;

pub use crate::address::{Address, ChosenBy};
pub use crate::archive::{
    ARCHIVE_MAX_FILE, ARCHIVE_VERSION, Archive, ArchiveHook, ArchiveId, ArchiveOptions,
    ArchiveOutcome, ArchivePlan, ArchivePlanned, ArchiveRecords, ArchiveRefusal, ArchiveState,
    ArchivedCheckout, ArchivedOrigin, ArchivedRemoval, Archives, DeclaredPaths, EarlierArchive,
    FileStatus, HOST_ARCHIVE_VERSION, Held, HookError, HostFile, IgnoredEntry, IgnoredKind,
    IgnoredSource, KEPT_NAMESPACE, Kept, KeptStash, KeptWip, LostPin, MOST_HOST_FILE_BYTES,
    MOST_HOST_FILES, MirrorLoss, NO_HOST_ARCHIVE_VERSION, OLDER_ARCHIVE_VERSION, OtherFiles,
    PortChange, PutBack, RestoreMark, RestoreOptions, RestoreOutcome, RestorePlan, RestorePlanned,
    RestoreRefusal, Restored, RootEntry, RootKind, StoppedBranch, StoppedRestore, TestOutput,
    Uncommitted, Unkeepable, Unkept, UnkeptKind, Unrestored, UnusableReason, WIP_MESSAGE,
    path_is_free,
};
pub use crate::backend::{
    Backend, Changes, Concealed, Files, FindsRewritten, Head, HeldBy, HeldCommit, HeldCommits,
    Hidden, INITIALIZING, KnowsOrigin, LargeFile, LinkedWorktree, Listed, ListsCheckouts,
    LocalNames, Operation, OriginHeads, OriginReport, OwnSubmodules, Paused, RefHolder,
    ReportedBranch, Repositories, Repository, RepositorySearch, Rewritten, SkipsSubmodules,
    StashEntry, SubmoduleWork, Unread, WipCommits, WipTrees,
};
pub use crate::branch_name::{BadBranchName, BranchName, MOST_BRANCH_BYTES};
pub use crate::clone::{Cloned, UNSUPPORTED};
pub use crate::disk::service_data::{ServiceData, ServiceSecret};
pub use crate::disk::{Cleaned, DiskUsage, DisposablePath, FailedPath, KeptPath};
pub use crate::disposable::{
    BadGlob, CLONE_NEVER, DEFAULT_CLONE_ON_NEW, DisposableSet, DisposableSource, PathGlob,
    TEST_OUTPUT,
};
pub use crate::error::{Error, STOP_CREATING, SshRefusal};
pub use crate::file_schema::file_schema;
pub use crate::git::{
    CHECKOUT_DEADLINE, FETCH_DEADLINE, Git, InnerRepository, LOCAL_DEADLINE, MOST_OUTPUT_BYTES,
};
pub use crate::host::{BadHost, Host, HostName, MOST_HOST_NAME_BYTES, MOST_MANIFEST_FILE_BYTES};
pub use crate::lifecycle::{
    ArchiveDeleted, Archived, Expired, ExpiryRecords, Finish, FinishDone, Finished, Forget, InUse,
    Leftovers, Lifecycle, RemovalDone, RemovalStep, RemoveAsked, Removed, RepairDone, Repairing,
    Restoration, RetireDone, Unexpired, UnfinishedRemoval, VolumesAsked,
};
pub use crate::lookup::{ManifestInputs, ManifestSource, TaskHome, checkout_prefix, prefixed};
pub use crate::manifest::deployed::{ConsumerValue, Deployed, DeployedUrl};
pub use crate::manifest::{
    AWS_PROFILE, AwsField, BadCommand, Command, Container, DEFAULT_READY_TIMEOUT, ENV, EnvValue,
    FormerDatabases, GITHUB_LOGIN, HostSource, IgnoredTable, Joined, LogPattern, MANIFEST_FILE,
    MANIFEST_VERSION, MOST_MANIFEST_BYTES, MOST_READY_SECONDS, Manifest, ManifestCopy,
    ManifestError, ManifestFile, ManifestProblem, Mistake, MistakeKind, OtherUnit, Permissions,
    Process, Published, Ready, ReadyCheck, Secret, Selected, SharedDatabase, StarmapFound, Task,
    TaskName, Unit, UnknownUnit, ignored_tables, mistakes,
};
pub use crate::marker::{MARKER_FILE, Marker, ensure as ensure_marker};
pub use crate::merged::{
    GitHub, HELPER_DEADLINE, MergeTips, PullRequestAnswer, PullRequests, Unchecked, Verdict,
    update_board_mount,
};
pub use crate::mirror::RepoOrigin;
pub use crate::name::{
    BadName, MOST_NAME_BYTES, Quoted, QuotedPath, WorkspaceName, is_quotable, quoted, quoted_path,
};
pub use crate::phase_plan::secrets::{
    AskedSecret, Consumer, KEYCHAIN, KeychainItem, KeychainPlace, ONE_PASSWORD, SECRET_WAIT,
    SecretFailure, SecretProblem, SecretSource, SourceFailure, TaskConsumer, TaskSecrets,
    UNLOCK_WAIT, forget_keychain, keychain_service, spoken,
};
pub use crate::phase_plan::{
    BindTarget, CallerEnvironment, MAIN, MissingRepo, NeedTarget, PASSED_THROUGH, PHASE_SETS,
    ProvidedBind, RefusedBind, RefusedBinds, Unrunnable, UnrunnableKind,
};
pub use crate::ports::DEFAULT_PORT_RANGE;
pub use crate::preflight::{Approvals, CHECK_TIMEOUT, Checked, Outcome, Preflight};
pub use crate::printable::{each_in_quotes, in_quotes, printable};
pub use crate::process::process_table;
pub use crate::provision::{
    MysqlSpec, PostgresSpec, ProvisionError, Spec as ProvisionSpec, provision,
};
pub use crate::proxy::{
    Authority, Check as ProxyCheck, CheckRow as ProxyCheckRow, CheckState as ProxyCheckState,
    DOMAIN as ROUTE_DOMAIN, Declared, Derived, Ensured, ForwardVerb, Proxy, ProxyError,
    ProxyProblem, Resolution, Resolver, Route, Settings as ProxySettings, Shadowed, ShadowedHost,
    Status as ProxyStatus, SyncMode, Synced, SystemResolver, derive as derive_routes,
    line_for as hosts_line, missing as missing_hosts,
};
pub use crate::record::{
    AGENTS_FILE, BackendKind, BoardMount, CLONE_RECORD_VERSION, Checkout, HOST_RECORD_VERSION,
    HostData, HostKey, ID_RECORD_VERSION, MOST_HOST_DATA_BYTES, MOST_HOST_KEY_BYTES,
    MOST_HOST_VALUES, MULTI_CHECKOUT_RECORD_VERSION, Made, RECORD_VERSION, Reclaimed,
    WORKTREE_RECORD_VERSION, Workspace, WorkspaceKind, WorkspaceState, agents_text,
};
pub use crate::redacted::Redacted;
pub use crate::repo_url::{GitRemote, RepoUrl, RepoUrlError};
pub use crate::runs::{
    Access, Admission, AgentMarker, Asked, AskedUnit, AskedWrite, BeforeBuilds, Beside, BuildEnd,
    BuildStop, BuildsPassed, CommandEnd, DownOutcome, DownResult, Exec, ExecEnd, ExecTarget,
    ExitReason, FailedStart, Footprint, GrantRepository, Granting, Kind, LogOutput, MiseListing,
    MiseTaskName, Needed, Outside, PermissionAsk, Place, PreparedTask, ProcessNote, ProcessState,
    ProcessStatus, RenamedVolume, Routine, Runs, STOP_GRACE, SecretAsk, SecretAsks, Starting,
    StillNeeded, TaskEnd, TaskServices, TaskStart, Toucher, Unapproved, Unstoppable, UpOutcome,
    Volumes, Waited, WorkspaceLock, WriteReason, phase_state,
};
pub use crate::service::native::mysql::DatabaseProblem as MysqlDatabaseProblem;
pub use crate::service::native::mysql::server::{
    PASSWORD_VARIABLE as MYSQL_PASSWORD_VARIABLE, Server as MysqlServer,
    ServerError as MysqlServerError, prepare as prepare_mysql, serve as serve_mysql,
};
pub use crate::service::native::postgres::{
    Cluster as PostgresCluster, ClusterError as PostgresClusterError,
    PASSWORD_VARIABLE as POSTGRES_PASSWORD_VARIABLE, SECRET_VARIABLE as SERVICES_SECRET_VARIABLE,
    prepare as prepare_postgres, serve as serve_postgres,
};
pub use crate::service::{
    ACCOUNT, AWS_PREFIX, AttributeType, Backend as ServiceBackend, COMMON_VARIABLES,
    Collation as PostgresCollation, Extension as PostgresExtension, Family as ServiceFamily, HOST,
    Index, KeyAttribute, MOST_VISIBILITY_SECONDS, MYSQL_APP, POSTGRES_APP, PROVISION_APP,
    Placeholder, Queue, REDIS_APP, REGION, RESERVED_PREFIX, SERVICES_APP, SERVICES_READY, SMTP_APP,
    Service, ServiceKind, ServiceValue, Table, Urls as ServiceUrls,
};
pub use crate::store::{Created, LOCK_WAIT, MOST_RECORD_BYTES, Records, Store};
pub use crate::template::{
    Found as FoundTemplate, TEMPLATE_TABLE, Template, find as find_template,
};
pub use crate::workspaces::{
    AddOutcome, Allow, ApartCommits, BranchFate, CheckoutRemoval, CommittedFile, CommittedRepos,
    CreateOptions, DISPOSABLE, Fate, MIRROR_WAIT, Mode, NewOutcome, Removal, RemovalKind,
    RemovalOutcome, RemovalPlan, Repo, RepoSource, Start, StartRefusal, StartRefused, Workspaces,
    folder_name,
};
pub use phase;
#[cfg(test)]
mod docs_tests;
#[cfg(test)]
mod testing;
