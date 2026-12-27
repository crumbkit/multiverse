//! Builds the sandbox of one process from the plan and the caller's `PATH`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::engine::keeper::KeeperCommand;
use crate::engine::run::{Op, Settings};
use crate::name::{AppName, WorkspaceId};
use crate::plan::{AppPlan, Plan, ProcessPlan, RunnerKind, write_paths};
use crate::sandbox::{
    self, AppDirs, Context, Platform, SandboxError, SandboxSpec, UNDECLARED, WorkspacePaths,
};
use crate::source::Source;

#[cfg(test)]
mod tests;

impl Op<'_, '_> {
    /// Returns the sandbox of `process` of `app`, whose keeper runs as
    /// `command`, or `None` when it runs unsandboxed: its app declares no
    /// permissions, or this machine offers no sandbox.
    pub(super) fn sandbox(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
        command: &KeeperCommand,
    ) -> Result<Option<SandboxSpec>, SandboxError> {
        process_sandbox(
            &self.engine.settings,
            &self.sandbox_scope(),
            app,
            process,
            command,
        )
    }

    /// Returns the sandbox of `process` of `app`, as [`Op::sandbox`] does,
    /// built with `path` as the inherited `PATH`.
    pub(super) fn sandbox_from(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
        command: &KeeperCommand,
        path: Option<&str>,
    ) -> Result<Option<SandboxSpec>, SandboxError> {
        sandbox_with_path(
            &self.engine.settings,
            &self.sandbox_scope(),
            app,
            process,
            command,
            path,
        )
    }

    /// Returns the workspace that this operation builds sandboxes for.
    fn sandbox_scope(&self) -> SandboxScope<'_> {
        SandboxScope {
            workspace: &self.workspace,
            workspace_paths: &self.workspace_paths,
            ports: &self.ports,
            writes: &self.writes,
        }
    }
}

/// Returns the loopback ports that each app of `plan` serves: the port each
/// host process listens on, the ports a sandboxed app's `listen` names and
/// the ports each container process publishes.
/// An app's `ports` also hold the ports its processes receive from other
/// apps, and those belong to the apps that serve them, so naming an app in
/// `connect` opens only the ports it serves. A host process that listens on
/// a port without naming it as its `port` serves nothing here.
pub(crate) fn app_ports(plan: &Plan) -> BTreeMap<AppName, BTreeSet<u16>> {
    plan.apps()
        .iter()
        .map(|app| {
            let served = app
                .processes
                .iter()
                .flat_map(|process| process.port.iter().chain(process.publish.keys()))
                .chain(app.permissions.iter().flat_map(|granted| &granted.listen))
                .filter_map(|name| app.ports.get(name))
                .map(|port| port.get())
                .collect();
            (app.name.clone(), served)
        })
        .collect()
}

/// Returns the paths that the sandboxed apps of `plan` may write: each app's
/// `write` entries, and its own directories under `state_dir`. An entry
/// stands by the place that it resolves to and by its own name in its
/// resolved directory, so the set names a link in the entry's place as well
/// as the link's target.
pub(crate) fn app_writes(plan: &Plan, state_dir: &Path) -> BTreeSet<PathBuf> {
    plan.apps()
        .iter()
        .filter(|app| app.runner == RunnerKind::Host && app.permissions.is_some())
        .flat_map(|app| {
            let own = AppDirs::of(state_dir, plan.id(), &app.name);
            write_paths(app)
                .into_iter()
                .flat_map(|(entry, path)| [write_name(app, entry), Some(path)])
                .flatten()
                .chain([own.state, own.tmp])
        })
        .collect()
}

/// Returns the name of `entry`, an entry of the `write` of `app`: its
/// directory resolved, and its last name as it stands. Returns `None` for an
/// app without a checkout.
fn write_name(app: &AppPlan, entry: &str) -> Option<PathBuf> {
    let Source::Checkout { dir, .. } = &app.source else {
        return None;
    };
    let path: PathBuf = dir.join(entry).components().collect();
    Some(sandbox::canonical(path.parent()?).join(path.file_name()?))
}

/// The workspace that a process's sandbox is built for.
pub(crate) struct SandboxScope<'a> {
    /// The workspace's stable id.
    pub(crate) workspace: &'a WorkspaceId,
    /// The workspace's own directory and protected paths.
    pub(crate) workspace_paths: &'a WorkspacePaths,
    /// The loopback ports that each app of the plan serves.
    pub(crate) ports: &'a BTreeMap<AppName, BTreeSet<u16>>,
    /// The paths that the sandboxed apps of the plan may write.
    pub(crate) writes: &'a BTreeSet<PathBuf>,
}

/// Returns the sandbox of `process` of `app` in `scope`, launched through
/// `command`, or `None` when it runs unsandboxed: its app declares no
/// permissions, or this machine offers no sandbox. A keeper's start of the
/// process and `exec` in the process's context both build it here, so
/// both run under the same sandbox.
pub(crate) fn process_sandbox(
    settings: &Settings<'_>,
    scope: &SandboxScope<'_>,
    app: &AppPlan,
    process: &ProcessPlan,
    command: &KeeperCommand,
) -> Result<Option<SandboxSpec>, SandboxError> {
    let path = settings.inherited.get("PATH").map(String::as_str);
    sandbox_with_path(settings, scope, app, process, command, path)
}

/// Returns no sandbox for `app`, which would run without one for `reason`.
///
/// # Errors
///
/// Returns [`SandboxError::Required`] for a server that the host program
/// itself plans, which never runs unsandboxed.
fn unsandboxed(app: &AppPlan, reason: &str) -> Result<Option<SandboxSpec>, SandboxError> {
    if app.own_server.is_some() {
        return Err(SandboxError::Required(reason.to_owned()));
    }
    Ok(None)
}

/// Returns the sandbox of `process` of `app`, as [`process_sandbox`]
/// does, built with `path` as the inherited `PATH`. The hash of what a
/// process is launched from builds it with no `PATH`, so it leaves out the
/// grants that come only from `PATH`.
fn sandbox_with_path(
    settings: &Settings<'_>,
    scope: &SandboxScope<'_>,
    app: &AppPlan,
    process: &ProcessPlan,
    command: &KeeperCommand,
    path: Option<&str>,
) -> Result<Option<SandboxSpec>, SandboxError> {
    let Some(permissions) = &app.permissions else {
        return unsandboxed(app, UNDECLARED);
    };
    if let Platform::Unavailable(reason) = sandbox::platform() {
        return unsandboxed(app, &reason);
    }
    let context = Context {
        state_dir: settings.state_dir,
        workspace: scope.workspace,
        workspace_paths: scope.workspace_paths,
        path,
        home: settings.inherited.get("HOME").map(Path::new),
        protected: settings.protected,
        writes: scope.writes,
        // The plan refuses a `connect` that names anything but an app the
        // app depends on, so each name here parses as such an app.
        connect: permissions
            .connect
            .iter()
            .filter_map(|name| name.parse::<AppName>().ok())
            .filter_map(|name| scope.ports.get(&name))
            .flatten()
            .copied()
            .collect(),
        launcher: sandbox::launcher(command.program(), command.leading())?,
    };
    sandbox::spec(app, process, permissions, &context).map(Some)
}
