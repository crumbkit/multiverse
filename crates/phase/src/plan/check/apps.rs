//! The rules for a plan's apps: their names, their order, their sources and
//! overrides, and the paths that two of them write. [`check_apps`] checks
//! every rule of a plan, and calls those in `processes` and `permissions`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::permissions::check_permissions;
use super::processes::{check_container, check_process, names_file_inside};
use super::{PermissionProblem, PlanError, STATE, SourceProblem};
use crate::name::is_variable_name;
use crate::plan::{AppPlan, RunnerKind};
use crate::source::Source;

/// Checks the rules of [`Plan::new`](crate::plan::Plan::new).
pub(in crate::plan) fn check_apps(apps: &[AppPlan]) -> Result<(), PlanError> {
    let mut by_name = BTreeMap::new();
    for app in apps {
        if by_name.insert(&app.name, app).is_some() {
            return Err(PlanError::DuplicateApp {
                app: app.name.clone(),
            });
        }
    }
    for app in apps {
        if let Some(depends) = app
            .depends
            .iter()
            .find(|depends| !by_name.contains_key(depends))
        {
            return Err(PlanError::UnknownDependency {
                app: app.name.clone(),
                depends: depends.clone(),
            });
        }
    }
    let graph = apps
        .iter()
        .map(|app| (&app.name, app.depends.as_slice()))
        .collect();
    if let Some(apps) = find_cycle(&graph) {
        return Err(PlanError::DependencyCycle { apps });
    }
    for app in apps {
        check_app(app)?;
        check_permissions(app, |name| by_name.contains_key(name)).map_err(|problem| {
            PlanError::BadPermissions {
                app: app.name.clone(),
                problem,
            }
        })?;
    }
    check_shared_writes(apps)
}

/// Checks that no host app may write a path strictly inside a path that
/// another host app may write, so one sandboxed app cannot replace a name
/// in the other's directory with a symbolic link. Two apps may write the
/// same path, because the sandbox refuses a write path that a link leads
/// elsewhere, and a link that either app makes inside the path resolves
/// outside the other's grant.
fn check_shared_writes(apps: &[AppPlan]) -> Result<(), PlanError> {
    let writes: Vec<(&AppPlan, Vec<(&String, PathBuf)>)> = apps
        .iter()
        .filter(|app| app.runner == RunnerKind::Host)
        .map(|app| (app, write_paths(app)))
        .collect();
    for (index, (app, paths)) in writes.iter().enumerate() {
        for (other, other_paths) in writes.iter().skip(index + 1) {
            for (entry, path) in paths {
                if other_paths.iter().any(|(_, other_path)| {
                    path != other_path
                        && (path.starts_with(other_path) || other_path.starts_with(path))
                }) {
                    return Err(PlanError::BadPermissions {
                        app: app.name.clone(),
                        problem: PermissionProblem::SharedWrite {
                            path: (*entry).clone(),
                            other: other.name.clone(),
                        },
                    });
                }
            }
        }
    }
    Ok(())
}

/// Returns each entry of the `write` of `app` apart from `$STATE`, with
/// the path it names: a relative entry joined to the app's checkout, with
/// its symbolic links resolved, so two names of one directory compare
/// equal.
pub(super) fn write_paths(app: &AppPlan) -> Vec<(&String, PathBuf)> {
    let checkout = match &app.source {
        Source::Checkout { dir, .. } => dir.clone(),
        Source::Release { .. } | Source::Image { .. } => PathBuf::new(),
    };
    app.permissions
        .iter()
        .flat_map(|permissions| &permissions.write)
        .filter(|entry| entry.as_str() != STATE)
        .map(|entry| {
            let path: PathBuf = checkout.join(entry).components().collect();
            (entry, crate::sandbox::canonical(&path))
        })
        .collect()
}

/// Returns the first cycle in `graph`, which maps each name to the names it
/// depends on, as the names of the cycle in dependency order, ending with
/// the name it starts with. Every name that `graph` depends on is one of its
/// keys. The walk is depth first, with an explicit stack in place of
/// recursion, so a long chain of dependencies cannot overflow the call
/// stack.
fn find_cycle<'a, N: Ord + Clone>(graph: &BTreeMap<&'a N, &'a [N]>) -> Option<Vec<N>> {
    // `done` holds the names whose dependencies hold no cycle.
    let mut done: BTreeSet<&N> = BTreeSet::new();
    for &start in graph.keys() {
        if done.contains(start) {
            continue;
        }
        // Each entry is a name on the current path and the index of its next
        // dependency to visit.
        let mut stack: Vec<(&N, usize)> = vec![(start, 0)];
        while let Some(&(name, next)) = stack.last() {
            let depends = graph.get(name).copied().unwrap_or_default();
            let Some(depend) = depends.get(next) else {
                done.insert(name);
                stack.pop();
                continue;
            };
            if let Some(top) = stack.last_mut() {
                top.1 = next + 1;
            }
            if done.contains(depend) {
                continue;
            }
            if let Some(position) = stack.iter().position(|(seen, _)| *seen == depend) {
                let mut cycle: Vec<N> = stack
                    .iter()
                    .skip(position)
                    .map(|(seen, _)| (*seen).clone())
                    .collect();
                cycle.push(depend.clone());
                return Some(cycle);
            }
            stack.push((depend, 0));
        }
    }
    None
}

/// Checks one app's source, ports, overrides, container options and
/// processes.
fn check_app(app: &AppPlan) -> Result<(), PlanError> {
    let suits = match (&app.runner, &app.source) {
        (RunnerKind::Host, Source::Release { .. } | Source::Checkout { .. })
        | (RunnerKind::Container, Source::Image { .. }) => true,
        (RunnerKind::Host, Source::Image { .. })
        | (RunnerKind::Container, Source::Release { .. } | Source::Checkout { .. }) => false,
    };
    if !suits {
        return Err(PlanError::RunnerMismatch {
            app: app.name.clone(),
            runner: app.runner,
        });
    }
    check_source(&app.source).map_err(|problem| PlanError::BadSource {
        app: app.name.clone(),
        problem,
    })?;
    if let Some(port) = app
        .permissions
        .iter()
        .flat_map(|permissions| permissions.listen.iter())
        .find(|port| !app.ports.contains_key(*port))
    {
        return Err(PlanError::UnknownPort {
            app: app.name.clone(),
            port: port.clone(),
        });
    }
    if let Some(name) = app.overrides.iter().find(|name| !is_variable_name(name)) {
        return Err(PlanError::BadOverride {
            app: app.name.clone(),
            name: name.clone(),
        });
    }
    if let Some(name) = app.overrides.iter().find(|name| app.is_secret(name)) {
        return Err(PlanError::SecretOverride {
            app: app.name.clone(),
            name: name.clone(),
        });
    }
    check_container(app).map_err(|problem| PlanError::BadContainer {
        app: app.name.clone(),
        problem,
    })?;
    let mut processes = BTreeSet::new();
    for process in &app.processes {
        if !processes.insert(&process.name) {
            return Err(PlanError::DuplicateProcess {
                app: app.name.clone(),
                process: process.name.clone(),
            });
        }
        check_process(app, process).map_err(|problem| PlanError::BadProcess {
            app: app.name.clone(),
            process: process.name.clone(),
            problem,
        })?;
    }
    let graph = app
        .processes
        .iter()
        .map(|process| (&process.name, process.depends.as_slice()))
        .collect();
    if let Some(processes) = find_cycle(&graph) {
        return Err(PlanError::ProcessCycle {
            app: app.name.clone(),
            processes,
        });
    }
    Ok(())
}

/// Checks an app's source's paths.
fn check_source(source: &Source) -> Result<(), SourceProblem> {
    match source {
        Source::Checkout { dir, build } => {
            if !dir.is_absolute() {
                return Err(SourceProblem::RelativeCheckout(dir.clone()));
            }
            match build {
                Some(build) if !names_file_inside(&build.output) => {
                    Err(SourceProblem::OutputOutsideCheckout(build.output.clone()))
                }
                Some(_) | None => Ok(()),
            }
        }
        Source::Release { spec, .. } => {
            if !names_file_inside(&spec.binary) {
                return Err(SourceProblem::BinaryOutsideAsset(spec.binary.clone()));
            }
            Ok(())
        }
        Source::Image { .. } => Ok(()),
    }
}
