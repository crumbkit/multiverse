//! The places that hold a workspace's tasks: each checkout, and the workspace
//! manifest of a workspace with several checkouts.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{checkout_prefix, prefixed};
use crate::manifest::{Manifest, ManifestError, Task, TaskName};
use crate::record::Workspace;

/// One place that holds tasks of a workspace: a checkout, or the workspace
/// manifest of a workspace with several checkouts.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TaskHome {
    /// The checkout's folder, or `None` for the workspace manifest of a
    /// workspace with several checkouts.
    pub checkout: Option<String>,
    /// The directory that each task's `dir` is relative to.
    pub root: PathBuf,
    /// The tasks that the manifest of this place declares.
    pub tasks: BTreeMap<TaskName, Task>,
    /// The ports of this checkout whose names differ in the merged
    /// manifest: each name in the checkout's own file, with its name in the
    /// merged manifest. It is empty when the names are the same, as in a
    /// workspace with one checkout.
    pub own_ports: BTreeMap<String, String>,
}

impl TaskHome {
    /// Returns the place `checkout`, whose tasks `tasks` run below `root`.
    #[must_use]
    pub const fn new(
        checkout: Option<String>,
        root: PathBuf,
        tasks: BTreeMap<TaskName, Task>,
    ) -> Self {
        Self {
            checkout,
            root,
            tasks,
            own_ports: BTreeMap::new(),
        }
    }
}

impl Workspace {
    /// Returns the places that hold the workspace's tasks, one for each
    /// checkout. A workspace with one checkout reads its tasks from the one
    /// manifest that [`Workspace::manifest`] reads. A workspace with several
    /// keeps each file's tasks apart, because a merged manifest cannot hold
    /// one name twice, and adds the workspace manifest first when it exists.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file.
    pub fn task_homes(&self) -> Result<Vec<TaskHome>, ManifestError> {
        let tasks_of = |manifest: Option<Manifest>| manifest.unwrap_or_default().tasks;
        if !self.has_several_checkouts() {
            return Ok(vec![TaskHome {
                checkout: self
                    .manifest_checkout()
                    .map(|checkout| checkout.name.clone()),
                root: self.manifest_root().to_path_buf(),
                tasks: tasks_of(self.manifest()?),
                own_ports: BTreeMap::new(),
            }]);
        }
        let mut homes = Vec::new();
        if let Some(manifest) = self.workspace_manifest()? {
            homes.push(TaskHome {
                checkout: None,
                root: self.path.clone(),
                tasks: manifest.tasks,
                own_ports: BTreeMap::new(),
            });
        }
        for checkout in &self.checkouts {
            let manifest = Manifest::read_as(&checkout.path, &self.names)?.unwrap_or_default();
            let prefix = checkout_prefix(&checkout.name);
            // A task's needs name its checkout's postgres services by their
            // merged names, as the processes' do.
            let tasks = manifest
                .services_renamed(&|name| prefixed(&prefix, name))
                .tasks;
            homes.push(TaskHome {
                checkout: Some(checkout.name.clone()),
                root: checkout.path.clone(),
                own_ports: manifest
                    .ports
                    .iter()
                    .map(|port| (port.clone(), prefixed(&prefix, port)))
                    .collect(),
                tasks,
            });
        }
        Ok(homes)
    }
}
