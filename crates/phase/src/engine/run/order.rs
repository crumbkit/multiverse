//! Which apps and processes an operation acts on, and in what order.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::{AppPlan, Plan, ProcessPlan};
use crate::record::run::{AppEntry, RunRecord};
use crate::select::Selection;

/// The processes of one app that an operation acts on, in dependency
/// order.
#[derive(Debug)]
pub(super) struct Chosen<'p> {
    /// The app.
    pub(super) app: &'p AppPlan,
    /// Its processes that the operation acts on.
    pub(super) processes: Vec<&'p ProcessPlan>,
}

/// Returns the apps and processes of `plan` that `select` names, in
/// dependency order. With `depends`, it adds every process of each app
/// that a chosen app depends on, and each process of a chosen app that a
/// chosen process depends on.
///
/// # Errors
///
/// Returns [`PhaseError::UnknownTarget`] when `select` names an app or a
/// process that `plan` lacks.
pub(super) fn choose<'p>(
    plan: &'p Plan,
    select: &Selection,
    depends: bool,
) -> Result<Vec<Chosen<'p>>, PhaseError> {
    // `None` stands for every process of the app.
    let mut wanted: BTreeMap<&AppName, Option<BTreeSet<&ProcessName>>> = BTreeMap::new();
    match select {
        Selection::All => {
            for app in plan.apps() {
                wanted.insert(&app.name, None);
            }
        }
        Selection::Only(targets) => {
            for target in targets {
                let unknown = || PhaseError::UnknownTarget {
                    target: target.to_string(),
                };
                let app = plan.app(&target.app).ok_or_else(unknown)?;
                let slot = wanted
                    .entry(&app.name)
                    .or_insert_with(|| Some(BTreeSet::new()));
                match &target.process {
                    None => *slot = None,
                    Some(name) => {
                        let process = app
                            .processes
                            .iter()
                            .find(|process| &process.name == name)
                            .ok_or_else(unknown)?;
                        if let Some(set) = slot {
                            set.insert(&process.name);
                        }
                    }
                }
            }
        }
    }
    if depends {
        add_depends(plan, &mut wanted);
    }
    Ok(sorted(plan.apps(), |app| &app.name, |app| &app.depends)
        .into_iter()
        .filter_map(|app| {
            let only = wanted.get(&app.name)?;
            let processes = sorted(
                &app.processes,
                |process| &process.name,
                |process| &process.depends,
            )
            .into_iter()
            .filter(|process| {
                only.as_ref()
                    .is_none_or(|only| only.contains(&process.name))
            })
            .collect();
            Some(Chosen { app, processes })
        })
        .collect())
}

/// Adds to `wanted` every process of each app that a wanted app depends
/// on, and each process that a wanted process depends on.
fn add_depends<'p>(
    plan: &'p Plan,
    wanted: &mut BTreeMap<&'p AppName, Option<BTreeSet<&'p ProcessName>>>,
) {
    let mut queue: Vec<&AppName> = wanted.keys().copied().collect();
    while let Some(name) = queue.pop() {
        let Some(app) = plan.app(name) else {
            continue;
        };
        for depend in &app.depends {
            if wanted.insert(depend, None) != Some(None) {
                queue.push(depend);
            }
        }
    }
    for (name, only) in wanted.iter_mut() {
        let (Some(app), Some(set)) = (plan.app(name), only.as_mut()) else {
            continue;
        };
        let mut queue: Vec<&ProcessName> = set.iter().copied().collect();
        while let Some(name) = queue.pop() {
            let Some(process) = app.processes.iter().find(|process| &process.name == name) else {
                continue;
            };
            for depend in &process.depends {
                if set.insert(depend) {
                    queue.push(depend);
                }
            }
        }
    }
}

/// Returns `items` in dependency order: each item after the items that it
/// depends on, and otherwise in the order of `items`. A dependency that
/// `items` lacks is ignored, and a cycle is broken where it closes.
pub(crate) fn sorted<T, N: PartialEq>(
    items: &[T],
    name: impl Fn(&T) -> &N,
    depends: impl Fn(&T) -> &[N],
) -> Vec<&T> {
    let mut done = vec![false; items.len()];
    let mut order = Vec::new();
    for at in 0..items.len() {
        visit(at, items, &name, &depends, &mut done, &mut order);
    }
    order
}

/// Adds the item at `at` to `order` after the items it depends on.
fn visit<'a, T, N: PartialEq>(
    at: usize,
    items: &'a [T],
    name: &impl Fn(&T) -> &N,
    depends: &impl Fn(&T) -> &[N],
    done: &mut [bool],
    order: &mut Vec<&'a T>,
) {
    let (Some(item), Some(seen)) = (items.get(at), done.get_mut(at)) else {
        return;
    };
    if *seen {
        return;
    }
    *seen = true;
    for depend in depends(item) {
        if let Some(found) = items.iter().position(|other| name(other) == depend) {
            visit(found, items, name, depends, done, order);
        }
    }
    order.push(item);
}

/// Returns the apps that `record` names, in the reverse of their
/// dependency order, so each app comes before the apps it depends on. An
/// app with processes or containers that the record's list of apps lacks,
/// as in a record of an earlier phase, comes first.
pub(super) fn stopping_order(record: &RunRecord) -> Vec<AppName> {
    let mut order: Vec<AppName> = sorted(&record.apps, |app| &app.name, |app| &app.depends)
        .into_iter()
        .map(|app| app.name.clone())
        .collect();
    let named = record
        .processes
        .iter()
        .map(|entry| &entry.app)
        .chain(record.containers.iter().map(|entry| &entry.app));
    for app in named {
        if !order.contains(app) {
            order.push(app.clone());
        }
    }
    order.reverse();
    order
}

/// Returns, for each position of `apps`, the earlier positions that have to
/// stop before it. `apps` holds the app of each unit that an operation
/// stops, in the order of [`stopping_order`] or in the reverse order of the
/// starts, and a unit is one process or the containers of one app.
///
/// A unit waits for the earlier units of its own app, because the record
/// does not say which process of an app needs which, and for those of each
/// app that depends on its app, directly or through other apps, also apps
/// that the operation does not stop. The record may lack an app in its list,
/// as in a record of an earlier phase, or list one that depends on an app
/// that it lacks, as after an `up` that failed before it reached that one.
/// Nothing says all that such an app needs, so its units and the others wait
/// for each other in the order of `apps`. A unit waits only for earlier ones,
/// so a cycle in the record keeps no unit from stopping.
pub(super) fn stops_after(record: Option<&RunRecord>, apps: &[&AppName]) -> Vec<Vec<usize>> {
    let listed = record.map_or(&[][..], |record| &record.apps);
    let needs: Vec<_> = apps.iter().map(|app| needs(listed, app)).collect();
    apps.iter()
        .zip(&needs)
        .enumerate()
        .map(|(at, (app, own))| {
            apps.iter()
                .zip(&needs)
                .take(at)
                .enumerate()
                .filter(|(_, (earlier, needed))| match (needed, own) {
                    (Some(needed), Some(_)) => earlier == &app || needed.contains(app),
                    _ => true,
                })
                .map(|(earlier, _)| earlier)
                .collect()
        })
        .collect()
}

/// Returns the apps that `app` depends on, directly or through other apps of
/// `listed`, or `None` when `listed` lacks `app` or one of them.
fn needs<'r>(listed: &'r [AppEntry], app: &AppName) -> Option<BTreeSet<&'r AppName>> {
    let entry = |name: &AppName| listed.iter().find(|entry| &entry.name == name);
    let mut found = BTreeSet::new();
    let mut queue = vec![entry(app)?];
    while let Some(next) = queue.pop() {
        for depend in &next.depends {
            if found.insert(depend) {
                queue.push(entry(depend)?);
            }
        }
    }
    Some(found)
}
