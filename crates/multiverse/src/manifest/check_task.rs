//! Checks a `[tasks.<name>]` table.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml::Spanned;

use super::parse::stays_inside;
use super::process::{Root, check_variable};
use super::raw::RawTask;
use super::starmap_file::check_starmap;
use super::{
    Command, CommandKey, Errors, Joined, ManifestError, Task, TaskName, services, task_name,
};
use crate::name::{quoted, quoted_path};
use crate::phase_plan::PHASE_SETS;
use crate::runs::AI_AGENT;
use crate::service::Service;

/// The prefix of the variables that name the workspace's ports and routes.
const VARIABLE_PREFIX: &str = "MXV_";

/// The prefixes of the variables that phase gives no process.
const LOADER_PREFIXES: [&str; 2] = ["LD_", "DYLD_"];

/// Checks the task `name` and returns its name and the task. Its `needs`
/// name services of `services` or of `joined`, and its `starmap` a file in
/// `root`.
pub(super) fn check_task(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    raw: &RawTask,
    services: &BTreeMap<String, Service>,
    joined: &Joined,
    root: &Root<'_>,
) -> Result<(TaskName, Task), ManifestError> {
    let task = name.get_ref();
    let task_name = TaskName::new(task)
        .map_err(|bad| errors.invalid(&name.span(), task_name::refusal(quoted(task), &bad)))?;
    let argv = Command::new(raw.argv.get_ref().clone()).map_err(|bad| {
        errors.invalid(
            &raw.argv.span(),
            bad.sentence(&format!("the task {}", quoted(task)), CommandKey::Argv),
        )
    })?;
    let dir = match &raw.dir {
        Some(dir) => {
            let path = PathBuf::from(dir.get_ref());
            if !stays_inside(&path) {
                return Err(errors.invalid(
                    &dir.span(),
                    format!(
                        "the dir {} of the task {task_q} is not a relative path inside the repository",
                        quoted_path(Path::new(dir.get_ref())), task_q = quoted(task)
                    ),
                ));
            }
            path
        }
        None => PathBuf::from("."),
    };
    let needs = services::check_needs(
        errors,
        task,
        &raw.needs,
        &raw.secrets.iter().collect::<Vec<_>>(),
        services,
        &joined.services,
        false,
    )?;
    let secrets = check_secrets(errors, task, &raw.secrets)?;
    let starmap = raw
        .starmap
        .as_ref()
        .map(|starmap| check_starmap(errors, task, starmap, root))
        .transpose()?;
    Ok((
        task_name,
        Task {
            dir,
            argv,
            needs,
            gate: raw.gate.unwrap_or(true),
            secrets,
            starmap,
        },
    ))
}

/// Checks the `secrets` of the task `task` and returns them: each is the name
/// of a variable, is listed once, and is none that mxv gives the task itself or
/// that no process receives.
fn check_secrets(
    errors: &Errors<'_>,
    task: &str,
    raw: &[Spanned<String>],
) -> Result<Vec<String>, ManifestError> {
    let mut secrets: Vec<String> = Vec::new();
    for variable in raw {
        check_variable(errors, task, variable)?;
        let name = variable.get_ref();
        let problem = if secrets.contains(name) {
            "twice"
        } else if gives(name) {
            "in `secrets`, and mxv gives the task that variable itself"
        } else if LOADER_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            "in `secrets`, and a name that starts with LD_ or DYLD_ configures the dynamic loader, so no task receives it"
        } else {
            secrets.push(name.clone());
            continue;
        };
        return Err(errors.invalid(
            &variable.span(),
            format!("the task {} lists {} {problem}", quoted(task), quoted(name)),
        ));
    }
    Ok(secrets)
}

/// Reports whether mxv gives a task the variable `name` itself, whatever
/// services it needs. `AI_AGENT` is among them, because a secret in its place
/// would let an mxv inside the task take an agent for a person.
fn gives(name: &str) -> bool {
    PHASE_SETS.contains(&name) || name == AI_AGENT || name.starts_with(VARIABLE_PREFIX)
}
