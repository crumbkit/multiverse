//! The code and the next steps of a plan that phase cannot run, by its kind.

use crumbkit::{Call, Code, Recovery, Then};
use multiverse::host_binary::BinaryRefusalCode;
use multiverse::{BindTarget, Unrunnable, UnrunnableKind};

use super::RunFailure;
use super::hints::{Missing, binds_steps};
use crate::caller::CONTAINER_GOES;
use crate::failures::RemoveFlags;
use crate::failures::steps::{Steps, retry_after};
use crate::{
    MANIFEST_PROVIDED_UNKNOWN, MANIFEST_STARMAP_INVALID, MANIFEST_UNRUNNABLE,
    MYSQL_DATA_UNREADABLE, MYSQL_SOCKET_PATH, PLAN_CHECK, POSTGRES_CLUSTER_UNREADABLE,
    POSTGRES_CLUSTER_VERSION, SERVICE_BINARY_MISSING, SERVICE_BINARY_TOO_OLD,
    SERVICE_BINARY_WRONG_SERVER, SERVICE_EXTENSION_MISSING, SERVICE_SANDBOX_UNAVAILABLE,
};

/// Returns the code of a plan that phase cannot run, by its `kind`.
pub(super) fn unrunnable_code(kind: &UnrunnableKind) -> Code<'static> {
    match kind {
        UnrunnableKind::ProvidedUnknown(_) => MANIFEST_PROVIDED_UNKNOWN,
        UnrunnableKind::StarmapInvalid { .. } => MANIFEST_STARMAP_INVALID,
        UnrunnableKind::ProvidedUnassigned(_) => MANIFEST_UNRUNNABLE,
        UnrunnableKind::TaskSecret { .. } => MANIFEST_UNRUNNABLE,
        UnrunnableKind::Check(_) => PLAN_CHECK,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::Missing,
            ..
        } => SERVICE_BINARY_MISSING,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::WrongServer,
            ..
        } => SERVICE_BINARY_WRONG_SERVER,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::NoSandbox,
            ..
        } => SERVICE_SANDBOX_UNAVAILABLE,
        UnrunnableKind::HostBinary { .. } => SERVICE_BINARY_TOO_OLD,
        UnrunnableKind::ClusterVersion => POSTGRES_CLUSTER_VERSION,
        UnrunnableKind::ClusterUnreadable => POSTGRES_CLUSTER_UNREADABLE,
        UnrunnableKind::ExtensionMissing => SERVICE_EXTENSION_MISSING,
        UnrunnableKind::MysqlSocketPath => MYSQL_SOCKET_PATH,
        UnrunnableKind::MysqlDataUnreadable => MYSQL_DATA_UNREADABLE,
        // The library marks the kind non-exhaustive, so a kind that a
        // later version adds reads as unrunnable until mxv gives it a code
        // of its own.
        UnrunnableKind::Plan => MANIFEST_UNRUNNABLE,
        _ => MANIFEST_UNRUNNABLE,
    }
}

/// A task as the caller of `mxv run` named it.
#[derive(Clone, Debug)]
pub(crate) struct TaskCall {
    /// The folder that `--repo` gave, which a task that several checkouts
    /// have needs.
    pub(crate) repo: Option<String>,
    /// Whether the caller gave `--no-services`.
    pub(crate) no_services: bool,
    /// Whether the caller gave `--now`.
    pub(crate) now: bool,
    /// The task's name and the words after it, which belong to the task.
    pub(crate) words: Vec<String>,
}

impl TaskCall {
    /// Returns the call that runs the task again in `workspace`, with
    /// `--no-services` when the caller gave it, because a run without the flag
    /// starts the services, and with `--now` when the caller gave it.
    pub(super) fn again(&self, workspace: &str) -> Call {
        self.call(workspace, self.no_services)
    }

    /// Returns the call that runs the task in `workspace`, and that starts no
    /// service when `no_services` is set.
    fn call(&self, workspace: &str, no_services: bool) -> Call {
        let mut run = Call::new(&["run"]).value("workspace", workspace);
        if let Some(repo) = &self.repo {
            run = run.value("repo", repo);
        }
        self.finish(run, no_services)
    }

    /// Returns the call that runs the task of the folder `checkout` in
    /// `workspace`, with the caller's own flags, or with the placeholder of
    /// `--repo` when there is no folder.
    pub(crate) fn in_checkout(&self, workspace: &str, checkout: Option<&String>) -> Call {
        let run = Call::new(&["run"]).value("workspace", workspace);
        let run = match checkout {
            Some(checkout) => run.value("repo", checkout),
            None => run.arg("repo"),
        };
        self.finish(run, self.no_services)
    }

    /// Returns `run` with `--no-services` when `no_services` is set, with
    /// `--now` when the caller gave it, and with the task and its words.
    fn finish(&self, mut run: Call, no_services: bool) -> Call {
        if no_services {
            run = run.flag("no_services");
        }
        if self.now {
            run = run.flag("now");
        }
        let words = self.words.iter();
        words.fold(run, |run, word| run.value("words", word))
    }

    /// Returns the step that runs the task in `workspace` and starts no
    /// service, or `None` when a word holds a character that no command line
    /// prints.
    fn without_services(&self, workspace: &str) -> Option<Recovery> {
        let run = self.call(workspace, true);
        crate::calls::prints(&run).then(|| {
            Recovery::after(
                "check that the task uses none of the workspace's services",
                Then::Run(run),
            )
        })
    }
}

/// Returns the call of `verb`, which is `mxv up` or `mxv restart`, in
/// `workspace`, with `--now` when `now` says that the caller gave it.
pub(super) fn start_call(verb: &'static [&'static str], workspace: &str, now: bool) -> Call {
    let call = Call::new(verb).value("workspace", workspace);
    if now { call.flag("now") } else { call }
}

impl RunFailure {
    /// Returns the failure of `unrunnable`, a plan of `workspace` that phase
    /// cannot run.
    pub(crate) fn unrunnable(workspace: String, unrunnable: Unrunnable) -> Self {
        Self::unrunnable_task(workspace, unrunnable, None)
    }

    /// Returns the failure [`RunFailure::unrunnable`] of a `mxv up` or a
    /// `mxv restart`, which had `--now` when `now` is set.
    pub(crate) fn unrunnable_start(workspace: String, unrunnable: Unrunnable, now: bool) -> Self {
        let mut failure = Self::unrunnable(workspace, unrunnable);
        if let Self::Unrunnable { now: given, .. } = &mut failure {
            *given = now;
        }
        failure
    }

    /// Returns the failure [`RunFailure::unrunnable`] of a `mxv run` of the
    /// mise task `task`, or of any other command when it is `None`.
    pub(crate) fn unrunnable_task(
        workspace: String,
        unrunnable: Unrunnable,
        task: Option<TaskCall>,
    ) -> Self {
        Self::Unrunnable {
            kind: Box::new(unrunnable.kind),
            workspace,
            unit: unrunnable.unit,
            message: unrunnable.message,
            mise_task: task.map(Box::new),
            now: false,
        }
    }
}

/// Returns the steps of a plan of `workspace` that phase cannot run, by its
/// `kind`. When this machine cannot start a service and the command was the
/// `mise_task`, the second step runs the task without its services, before
/// any step that loses data. `now` says that a step that starts units keeps the
/// `--now` that the caller gave.
pub(super) fn unrunnable_steps(
    kind: &UnrunnableKind,
    workspace: &str,
    mise_task: Option<&TaskCall>,
    now: bool,
) -> Steps {
    let mut steps = steps_of(kind, workspace, now);
    let step = mise_task
        .filter(|_| kind.is_of_a_service())
        .and_then(|task| task.without_services(workspace));
    steps.alternatives.splice(0..0, step);
    steps
}

/// Returns the steps of a plan of `workspace` that phase cannot run, by its
/// `kind`, for any command. A refusal of binds whose needs name repositories
/// that the workspace has no checkout of adds the repositories with
/// `mxv add`.
fn steps_of(kind: &UnrunnableKind, workspace: &str, now: bool) -> Steps {
    match kind {
        UnrunnableKind::ProvidedUnknown(binds) => binds_steps(
            workspace,
            &binds
                .iter()
                .map(|bind| {
                    let missing = match &bind.target {
                        BindTarget::Need(need) => need.missing_repo.as_ref(),
                        BindTarget::Unit { .. }
                        | BindTarget::Deployed { .. }
                        | BindTarget::Unread
                        | _ => None,
                    };
                    (
                        bind.variable.as_str(),
                        missing.map(Missing::of),
                    )
                })
                .collect::<Vec<_>>(),
        ),
        // The first start gives each port of the workspace a host port, and
        // the bind then resolves.
        UnrunnableKind::ProvidedUnassigned(_) => {
            Recovery::after(
                CONTAINER_GOES,
                Then::Run(start_call(&["up"], workspace, now)),
            )
            .into()
        }
        UnrunnableKind::StarmapInvalid { file } => retry_after(format!(
            "open the starmap file {} at each line that the message names and fix the problem that its code names, such as a malformed secret reference",
            file.as_deref().map_or_else(
                || "(not quoted)".to_owned(),
                |file| multiverse::quoted_path(file).to_string()
            )
        ))
        .into(),
        UnrunnableKind::Check(_) => retry_after(
            "fix what each failed check names in the manifest or the unit's starmap file",
        )
        .into(),
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::NoSandbox,
            program,
        } => retry_after(format!(
            "take {program} off the PATH that mxv runs with, so that mxv runs the other server that the message names, and install that server when it is not on that PATH"
        ))
        .into(),
        UnrunnableKind::HostBinary { program, .. } => retry_after(format!(
            "install {program} as the message says, so that it is on the PATH that mxv runs with"
        ))
        .into(),
        UnrunnableKind::ClusterVersion => Steps::from(retry_after(
            "put the PostgreSQL of the major version that made the cluster, which this error names, on PATH",
        ))
        .or(emptied(workspace, now, "cluster", "PostgreSQL"))
        .or(RemoveFlags::default().person(
            workspace,
            "check that you need nothing in the workspace or in its databases",
        )),
        UnrunnableKind::ClusterUnreadable => Steps::from(retry_after(
            "make the cluster's PG_VERSION that this error names readable by this user, or put it back when it is not there",
        ))
        .or(emptied(workspace, now, "cluster", "PostgreSQL")),
        UnrunnableKind::ExtensionMissing => {
            retry_after("install the extension that the message names for that PostgreSQL").into()
        }
        UnrunnableKind::MysqlSocketPath => Recovery::after(
            format!(
                "push what a new workspace needs of {workspace}, because a new one has only what origin holds; choose its name, and set XDG_DATA_HOME to a directory with a shorter path for each command on it"
            ),
            Then::Run(Call::new(&["new"]).arg("name").arg("repo").flag("no_sweep")),
        )
        .into(),
        UnrunnableKind::MysqlDataUnreadable => Steps::from(retry_after(
            "make the directory that this error names readable by this user",
        ))
        .or(emptied(workspace, now, "data directory", "MySQL")),
        UnrunnableKind::TaskSecret { variable, file } => retry_after(format!(
            "declare {variable} with source = \"secret\" in {}, and give it a bind there or a source in `[secrets.{variable}]`",
            file.as_deref().map_or_else(
                || "the starmap file".to_owned(),
                |file| multiverse::quoted_path(file).to_string()
            )
        ))
        .into(),
        UnrunnableKind::Plan | _ => {
            retry_after("fix what the message names in the manifest").into()
        }
    }
}

/// Returns the step for a person who gives up the databases of `server` in
/// the workspace `workspace`: its `directory` moves away, and the next start
/// makes an empty one.
fn emptied(workspace: &str, now: bool, directory: &str, server: &str) -> Recovery {
    Recovery::after(
        format!(
            "check that you can do without the workspace's {server} databases, stop its units and move the {directory} that this error names away, because the command then makes an empty one, and no app of the workspace finds its data; {CONTAINER_GOES}"
        ),
        Then::Terminal(start_call(&["up"], workspace, now)),
    )
}

/// Returns the causes of a plan that phase cannot run, by its `kind`: the
/// sentence of each bind that names no port, or of each failed check, when
/// there are several, and none otherwise, because the message already
/// says the one.
pub(super) fn unrunnable_causes(kind: &UnrunnableKind) -> Vec<String> {
    match kind {
        UnrunnableKind::ProvidedUnknown(binds) if binds.len() > 1 => {
            binds.iter().map(|bind| bind.message.clone()).collect()
        }
        UnrunnableKind::Check(failures) if failures.len() > 1 => failures
            .iter()
            .map(multiverse::needs::CheckFailure::sentence)
            .collect(),
        UnrunnableKind::Check(_)
        | UnrunnableKind::ProvidedUnknown(_)
        | UnrunnableKind::ProvidedUnassigned(_)
        | UnrunnableKind::StarmapInvalid { .. }
        | UnrunnableKind::HostBinary { .. }
        | UnrunnableKind::ClusterVersion
        | UnrunnableKind::ClusterUnreadable
        | UnrunnableKind::ExtensionMissing
        | UnrunnableKind::MysqlSocketPath
        | UnrunnableKind::MysqlDataUnreadable
        | UnrunnableKind::TaskSecret { .. }
        | UnrunnableKind::Plan => Vec::new(),
        _ => Vec::new(),
    }
}
