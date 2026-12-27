//! The sandbox of a command that runs beside a sandboxed process, and
//! whether a process has one.

use std::collections::{BTreeMap, BTreeSet};

use super::{target, unstartable};
use crate::engine::keeper::KeeperCommand;
use crate::engine::run::{
    SandboxScope, Settings, app_ports, app_writes, process_dir, process_sandbox,
};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::{AppPlan, Plan, ProcessPlan, RunnerKind};
use crate::sandbox::grant_program;

/// Reports whether `exec` runs a command in the context of `process` of
/// `app` in `plan` under the sandbox, in a session of its own.
///
/// # Errors
///
/// Returns [`PhaseError::UnknownTarget`] when the plan lacks the app or the
/// process.
pub(crate) fn sandboxed(
    plan: &Plan,
    app: &AppName,
    process: &ProcessName,
) -> Result<bool, PhaseError> {
    let (app, _) = target(plan, app, process)?;
    Ok(is_sandboxed(app))
}

/// Reports whether the processes of `app` run under the sandbox: it is a
/// host app that declares permissions, on a machine that offers a sandbox.
/// [`process_sandbox`] builds a sandbox for exactly these.
pub(super) fn is_sandboxed(app: &AppPlan) -> bool {
    app.runner == RunnerKind::Host
        && app.permissions.is_some()
        && matches!(
            crate::sandbox::platform(),
            crate::sandbox::Platform::Available(_)
        )
}

/// Returns the sandbox of `process` of `app`, as its keeper builds it but
/// without read of the keeper's own program, with read of the program
/// that `run` names, or `None` when the process runs unsandboxed. From
/// nono 0.82 a sandboxed process on macOS may exec a program only inside a
/// path it may read, as on Linux, so the grant lets the launcher start a
/// program outside the app's paths. [`grant_program`] grants that one
/// file, grants nothing for a file inside a path the app may write, which
/// that path's grant already covers, and refuses one that reaches a
/// protected path, before anything starts.
pub(super) fn sandbox(
    settings: &Settings<'_>,
    plan: &Plan,
    app: &AppPlan,
    process: &ProcessPlan,
    run: &[String],
    keeper: &KeeperCommand,
) -> Result<Option<crate::sandbox::SandboxSpec>, PhaseError> {
    let ports: BTreeMap<AppName, BTreeSet<u16>> = app_ports(plan);
    let writes = app_writes(plan, settings.state_dir);
    let scope = SandboxScope {
        workspace: plan.id(),
        workspace_paths: plan.workspace_paths(),
        ports: &ports,
        writes: &writes,
    };
    // The spec is built as the process's own with no command, so it grants
    // no read of the keeper's program, which the exec does not run. The
    // exec's own program gets its grant below, which covers that same file
    // when the exec names it.
    let commandless = ProcessPlan {
        run: Vec::new(),
        ..process.clone()
    };
    let built = || {
        let mut spec = process_sandbox(settings, &scope, app, &commandless, keeper)?;
        if let (Some(spec), Some(program)) = (&mut spec, run.first()) {
            grant_program(spec, program, &process_dir(app, process), &writes)?;
        }
        Ok(spec)
    };
    built().map_err(|error: crate::sandbox::SandboxError| {
        unstartable(
            app,
            process,
            format!("its sandbox cannot be built: {error}"),
        )
    })
}
