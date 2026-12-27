//! The stable code of each failure of the process verbs, and the list of
//! them.

use crumbkit::Code;

/// The code of a process verb that names no workspace, run outside every
/// workspace.
pub const WORKSPACE_NOT_CURRENT: Code = Code::from_spelling("mxv::workspace::not_current");
/// The code of a removal that running processes stop.
pub const WORKSPACE_RUNNING: Code = Code::from_spelling("mxv::workspace::running");
/// The code of `mxv add` to a workspace of one checkout whose containers'
/// volumes hold data under the names that adding a checkout prefixes.
pub const VOLUME_RENAMED: Code = Code::from_spelling("mxv::volume::renamed");
/// The code of a unit name that phase cannot run, such as one with an
/// uppercase letter.
pub const MANIFEST_UNIT_NAME: Code = Code::from_spelling("mxv::manifest::unit_name");
/// The code of a manifest that phase cannot run, such as one whose process
/// sets `PATH`.
pub const MANIFEST_UNRUNNABLE: Code = Code::from_spelling("mxv::manifest::unrunnable");
/// The code of a plan whose native service runs a server that the PATH of
/// host processes lacks.
pub const SERVICE_BINARY_MISSING: Code = Code::from_spelling("mxv::service::binary_missing");
/// The code of a plan whose native service runs a server older than the
/// oldest version mxv drives.
pub const SERVICE_BINARY_TOO_OLD: Code = Code::from_spelling("mxv::service::binary_too_old");
/// The code of a plan whose native service runs another server's program
/// of the same name, such as MariaDB's `mysqld`.
pub const SERVICE_BINARY_WRONG_SERVER: Code =
    Code::from_spelling("mxv::service::binary_wrong_server");
/// The code of a plan whose native service runs a server that mxv runs only
/// in its sandbox, on a machine that offers none.
pub const SERVICE_SANDBOX_UNAVAILABLE: Code =
    Code::from_spelling("mxv::service::sandbox_unavailable");
/// The code of a plan whose postgres service names an extension that the
/// PostgreSQL on the PATH of host processes lacks.
pub const SERVICE_EXTENSION_MISSING: Code = Code::from_spelling("mxv::service::extension_missing");
/// The code of a plan whose MySQL socket would have too long a path.
pub const MYSQL_SOCKET_PATH: Code = Code::from_spelling("mxv::mysql::socket_path");
/// The code of a plan whose MySQL data directory cannot be listed.
pub const MYSQL_DATA_UNREADABLE: Code = Code::from_spelling("mxv::mysql::data_unreadable");
/// The code of a plan whose PostgreSQL cluster another major version made.
pub const POSTGRES_CLUSTER_VERSION: Code = Code::from_spelling("mxv::postgres::cluster_version");
/// The code of a plan whose PostgreSQL cluster has a `PG_VERSION` that
/// cannot be read, or holds files and no `PG_VERSION`.
pub const POSTGRES_CLUSTER_UNREADABLE: Code =
    Code::from_spelling("mxv::postgres::cluster_unreadable");
/// The code of a removal that the workspace's docker volumes stop.
pub const WORKSPACE_VOLUMES: Code = Code::from_spelling("mxv::workspace::volumes");
/// The code of a checkout without an `mxv.toml`.
pub const MANIFEST_NOT_FOUND: Code = Code::from_spelling("mxv::manifest::not_found");
/// The code of a manifest key that the schema does not declare.
pub const MANIFEST_UNKNOWN_KEY: Code = Code::from_spelling("mxv::manifest::unknown_key");
/// The code of a manifest whose `version` a later version of mxv reads.
pub const MANIFEST_NEWER: Code = Code::from_spelling("mxv::manifest::newer");
/// The code of a manifest section that a later version of mxv reads.
pub const MANIFEST_RESERVED: Code = Code::from_spelling("mxv::manifest::reserved");
/// The code of a manifest that is not valid TOML of the schema.
pub const MANIFEST_INVALID: Code = Code::from_spelling("mxv::manifest::invalid");
/// The code of a manifest that exists and cannot be read.
pub const MANIFEST_UNREADABLE: Code = Code::from_spelling("mxv::manifest::unreadable");
/// The code of a unit that names `<checkout>/<unit>` of a checkout that
/// the workspace lacks and its workspace manifest does not mark deployed.
pub const MANIFEST_NO_CHECKOUT: Code = Code::from_spelling("mxv::manifest::no_checkout");
/// The code of two manifests of a workspace with several checkouts that
/// declare the same merged name.
pub const MANIFEST_NAME_CLASH: Code = Code::from_spelling("mxv::manifest::name_clash");
/// The code of a process's `starmap` file that is missing, is a symbolic
/// link, is not a regular file, or reaches outside its checkout.
pub const MANIFEST_STARMAP_FILE: Code = Code::from_spelling("mxv::manifest::starmap_file");
/// The code of a provided variable of a process's starmap file whose bind
/// names a unit or a port that the workspace's manifest does not have.
pub const MANIFEST_PROVIDED_UNKNOWN: Code = Code::from_spelling("mxv::manifest::provided_unknown");
/// The code of a process's starmap file that does not parse.
pub const MANIFEST_STARMAP_INVALID: Code = Code::from_spelling("mxv::manifest::starmap_invalid");
/// The code of a start whose dependency plan fails one of its checks, such
/// as a provided variable that the plan leaves unset.
pub const PLAN_CHECK: Code = Code::from_spelling("mxv::plan::check");
/// The code of a process name that the workspace does not know.
pub const PROCESS_NOT_FOUND: Code = Code::from_spelling("mxv::process::not_found");
/// The code of a process that exited before it was ready.
pub const PROCESS_EXITED: Code = Code::from_spelling("mxv::process::exited");
/// The code of a process that missed its readiness timeout.
pub const PROCESS_NOT_READY: Code = Code::from_spelling("mxv::process::not_ready");
/// The code of a process whose readiness port another program answered.
pub const PROCESS_FOREIGN_LISTENER: Code = Code::from_spelling("mxv::process::foreign_listener");
/// The code of a listen port that a descendant of a process holds from
/// outside the process's group.
pub const PROCESS_DETACHED_LISTENER: Code = Code::from_spelling("mxv::process::detached_listener");
/// The code of a process group that outlived SIGKILL.
pub const PROCESS_UNSTOPPABLE: Code = Code::from_spelling("mxv::process::unstoppable");
/// The code of a `build` that ended with a status other than 0.
pub const BUILD_FAILED: Code = Code::from_spelling("mxv::build::failed");
/// The code of a `build` that could not start.
pub const BUILD_UNSTARTABLE: Code = Code::from_spelling("mxv::build::unstartable");
/// The code of a `build` that outlived its deadline.
pub const BUILD_TIMED_OUT: Code = Code::from_spelling("mxv::build::timed_out");
/// The code of a task name that no manifest and no mise listing holds.
pub const TASK_UNKNOWN: Code = Code::from_spelling("mxv::task::unknown");
/// The code of a task name that several checkouts hold.
pub const TASK_AMBIGUOUS: Code = Code::from_spelling("mxv::task::ambiguous");
/// The code of a stored port that something outside the workspace holds.
pub const PORT_TAKEN: Code = Code::from_spelling("mxv::port::taken");
/// The code of a port name that the manifest does not declare.
pub const PORT_NOT_FOUND: Code = Code::from_spelling("mxv::port::not_found");
/// The code of a unit whose permissions no person granted.
pub const PERMISSIONS_NOT_GRANTED: Code = Code::from_spelling("mxv::permissions::not_granted");
/// The code of a unit that `mxv down` kept, because running units need it.
pub const PROCESS_STILL_NEEDED: Code = Code::from_spelling("mxv::process::still_needed");
/// The code of a unit that did not start, because no person granted it a
/// secret reference that its starmap file names.
pub const SECRET_NOT_GRANTED: Code = Code::from_spelling("mxv::secret::not_granted");
/// The code of a unit that did not start, because the store of one of its
/// secrets could not give the value in time.
pub const SECRET_UNAVAILABLE: Code = Code::from_spelling("mxv::secret::unavailable");
/// The code of a unit that did not start, because the manifest's `env`
/// writes a value for a variable that its starmap file declares a secret.
pub const SECRET_SET_IN_MANIFEST: Code = Code::from_spelling("mxv::secret::set_in_manifest");

/// Every code that a [`RunFailure`](super::RunFailure) or a `mxv run` failure returns.
pub(crate) const CODES: &[Code<'static>] = &[
    WORKSPACE_NOT_CURRENT,
    WORKSPACE_RUNNING,
    WORKSPACE_VOLUMES,
    VOLUME_RENAMED,
    MANIFEST_UNIT_NAME,
    MANIFEST_UNRUNNABLE,
    SERVICE_BINARY_MISSING,
    SERVICE_BINARY_TOO_OLD,
    SERVICE_BINARY_WRONG_SERVER,
    SERVICE_SANDBOX_UNAVAILABLE,
    SERVICE_EXTENSION_MISSING,
    POSTGRES_CLUSTER_VERSION,
    POSTGRES_CLUSTER_UNREADABLE,
    MYSQL_SOCKET_PATH,
    MYSQL_DATA_UNREADABLE,
    MANIFEST_NOT_FOUND,
    MANIFEST_UNKNOWN_KEY,
    MANIFEST_NEWER,
    MANIFEST_RESERVED,
    MANIFEST_INVALID,
    MANIFEST_UNREADABLE,
    MANIFEST_NAME_CLASH,
    MANIFEST_NO_CHECKOUT,
    MANIFEST_STARMAP_FILE,
    MANIFEST_PROVIDED_UNKNOWN,
    MANIFEST_STARMAP_INVALID,
    PLAN_CHECK,
    PROCESS_NOT_FOUND,
    PROCESS_EXITED,
    PROCESS_NOT_READY,
    PROCESS_FOREIGN_LISTENER,
    PROCESS_DETACHED_LISTENER,
    PROCESS_UNSTOPPABLE,
    BUILD_FAILED,
    BUILD_UNSTARTABLE,
    BUILD_TIMED_OUT,
    TASK_UNKNOWN,
    TASK_AMBIGUOUS,
    PORT_TAKEN,
    PORT_NOT_FOUND,
    PERMISSIONS_NOT_GRANTED,
    PROCESS_STILL_NEEDED,
    SECRET_NOT_GRANTED,
    SECRET_UNAVAILABLE,
    SECRET_SET_IN_MANIFEST,
];
