//! Gives the units of a workspace their host ports, and keeps two
//! workspaces from taking the same one.

use std::collections::{BTreeMap, BTreeSet};

use super::{Runs, WorkspaceLock};
use crate::archive::PortChange;
use crate::error::Error;
use crate::manifest::{Manifest, Process};
use crate::ports;
use crate::record::Workspace;
use crate::store::{self, Store};

impl Runs {
    /// Allocates a host port of the port range for each port of `manifest`
    /// that `workspace` does not hold, avoiding `avoid` and the ports that
    /// other workspaces in `store` hold, drops the ports of names that
    /// `manifest` no longer declares, and writes the record when it changed
    /// one. With `held`, which says that a process phase started may still
    /// run, it drops no port, because phase does not say which ports a
    /// running process received. It holds the lock `<runs>/.ports.lock` while it reads the other
    /// records and writes this one, so two workspaces that allocate at once
    /// never take the same port.
    pub(super) fn assign_ports(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        avoid: &BTreeSet<u16>,
        held: bool,
    ) -> Result<(), Error> {
        // The ledger holds the manifest's ports and the port of each
        // backend of its services.
        let ledger = manifest.ledger_ports();
        // A port that the manifest no longer names stays while a process
        // that received it still runs, so the old listener keeps its port
        // until `down`.
        let mut live = BTreeSet::new();
        if held {
            live.extend(workspace.ports.values().copied());
        }
        let before = workspace.ports.len();
        workspace
            .ports
            .retain(|port, number| ledger.contains(port) || live.contains(number));
        let dropped = workspace.ports.len() != before;
        if ledger.iter().all(|port| workspace.ports.contains_key(port)) {
            return if dropped {
                store.update(workspace)
            } else {
                Ok(())
            };
        }
        let _lock = store::lock(&self.dir.join(".ports.lock"), self.lock_wait)?;
        let mut reserved: BTreeSet<u16> = store
            .list()?
            .workspaces
            .iter()
            .filter(|other| other.name != workspace.name)
            .flat_map(|other| other.ports.values().copied())
            .collect();
        reserved.extend(workspace.ports.values().copied());
        reserved.extend(avoid);
        for port in &ledger {
            if !workspace.ports.contains_key(port) {
                let number = ports::allocate(&self.port_range, &reserved)?;
                reserved.insert(number);
                workspace.ports.insert(port.clone(), number);
            }
        }
        store.update(workspace)
    }

    /// Keeps each host port of `workspace`, a workspace that a restore
    /// rebuilt, that is still free and that no other workspace in `store`
    /// holds, replaces any other from the port range, as [`Runs::up`]
    /// assigns a port, and returns what changed. It calls `write` to write
    /// the record while it holds the lock of the ports, so no other
    /// workspace takes one of them first, and returns `None` when `write`
    /// reports that the record could not be written.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::list`], [`Error::Busy`],
    /// [`Error::NoFreePort`] and the errors of `write`.
    pub(crate) fn restored_ports(
        &self,
        workspace: &mut Workspace,
        store: &Store,
        write: impl FnOnce(&mut Workspace, &Store) -> Result<bool, Error>,
    ) -> Result<Option<Vec<PortChange>>, Error> {
        let _lock = store::lock(&self.dir.join(".ports.lock"), self.lock_wait)?;
        let changes = self.taken_ports(workspace, store)?;
        Ok(write(workspace, store)?.then_some(changes))
    }

    /// Replaces each port of `workspace` that another workspace in `store`
    /// holds or that something else has taken, and returns what changed.
    fn taken_ports(
        &self,
        workspace: &mut Workspace,
        store: &Store,
    ) -> Result<Vec<PortChange>, Error> {
        let mut reserved: BTreeSet<u16> = store
            .list()?
            .workspaces
            .iter()
            .filter(|other| other.name != workspace.name)
            .flat_map(|other| other.ports.values().copied())
            .collect();
        let held: BTreeSet<u16> = workspace.ports.values().copied().collect();
        let mut changes = Vec::new();
        for (name, number) in &mut workspace.ports {
            if !reserved.contains(number) && !ports::is_taken(*number) {
                continue;
            }
            let mut avoid = reserved.clone();
            avoid.extend(held.iter().copied());
            let replacement = ports::allocate(&self.port_range, &avoid)?;
            reserved.insert(replacement);
            changes.push(PortChange::new(name.clone(), *number, replacement));
            *number = replacement;
        }
        Ok(changes)
    }

    /// Returns which ports a restore of `workspace` would change, and
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::list`] and [`Error::NoFreePort`].
    pub fn planned_ports(
        &self,
        workspace: &Workspace,
        store: &Store,
    ) -> Result<Vec<PortChange>, Error> {
        let mut copy = workspace.clone();
        self.taken_ports(&mut copy, store)
    }

    /// Gives `workspace` new host ports for the ports `names` of
    /// `manifest`, or for every port when `names` is empty, each different
    /// from the port it held, and writes the record. The caller checks
    /// that no process of the workspace runs.
    ///
    /// # Errors
    ///
    /// Returns `Ok(Err(name))` for the first name that `manifest` does not
    /// declare, [`Error::WrongLock`] when `lock` is not the lock of
    /// `workspace`, and the errors of [`Store::update`], [`Error::Busy`]
    /// and [`Error::NoFreePort`].
    pub fn reset_ports(
        &self,
        lock: &WorkspaceLock,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Result<(), String>, Error> {
        lock.check(&workspace.name)?;
        let ledger = manifest.ledger_ports();
        if let Some(unknown) = names.iter().find(|name| !ledger.contains(name)) {
            return Ok(Err(unknown.clone()));
        }
        let mut old = BTreeSet::new();
        for port in &ledger {
            if (names.is_empty() || names.contains(port))
                && let Some(number) = workspace.ports.remove(port)
            {
                old.insert(number);
            }
        }
        self.assign_ports(store, workspace, manifest, &old, false)?;
        Ok(Ok(()))
    }
}

/// Returns the host ports that `declared` receives in `workspace`: those
/// of its `ports` by variable name, and those that its `env` values name
/// as `port.<name>`, such as `port.api` for `{port.api}`. A port that the
/// workspace does not hold yet is left out. Only the variables of `ports`
/// are in the process's environment.
pub(super) fn received(workspace: &Workspace, declared: &Process) -> BTreeMap<String, u16> {
    let placeholders = declared
        .env
        .values()
        .flat_map(|value| value.ports())
        .map(|port| (format!("port.{port}"), port));
    declared
        .ports
        .iter()
        .map(|(variable, port)| (variable.clone(), port.as_str()))
        .chain(placeholders)
        .filter_map(|(key, port)| workspace.ports.get(port).map(|number| (key, *number)))
        .collect()
}
