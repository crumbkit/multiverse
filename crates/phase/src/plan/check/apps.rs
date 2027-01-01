//! The rules for a plan's apps: their names, their order, their sources and
//! overrides. [`check_apps`] checks every rule of a plan, and calls those in
//! `processes`.

use std::collections::{BTreeMap, BTreeSet};

use super::processes::{check_process, names_file_inside};
use super::{PlanError, SourceProblem};
use crate::name::is_variable_name;
use crate::plan::AppPlan;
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
    }
    Ok(())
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

/// Checks one app's source, ports, overrides and processes.
fn check_app(app: &AppPlan) -> Result<(), PlanError> {
    check_source(&app.source).map_err(|problem| PlanError::BadSource {
        app: app.name.clone(),
        problem,
    })?;
    if let Some(name) = app.overrides.iter().find(|name| !is_variable_name(name)) {
        return Err(PlanError::BadOverride {
            app: app.name.clone(),
            name: name.clone(),
        });
    }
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
    }
}
