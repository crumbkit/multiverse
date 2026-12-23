//! Which manifest a workspace reads.
//!
//! A workspace may hold a manifest of its own at `<workspace>/mxv.toml`,
//! beside its `AGENTS.md` and above its checkouts, which `mxv new` writes
//! from `--manifest` or from a template.
//!
//! A workspace with one checkout reads exactly one manifest, from the
//! first of these that exists:
//!
//! 1. the workspace manifest, [`Workspace::manifest_file`];
//! 2. the `mxv.toml` at the root of the checkout;
//! 3. none, and the workspace is bare.
//!
//! The two files are never merged. Paths in either, such as a process's
//! `cwd` or a `disposable` glob, are relative to the checkout.
//!
//! A workspace with several checkouts reads a merged manifest, as
//! `crates/mxv/docs/decisions/multi-repository-manifests.md` describes:
//! the workspace manifest with its names as written and its paths relative
//! to the workspace's directory, and each checkout's own `mxv.toml` with
//! each process, container, port, volume and postgres service renamed
//! `<prefix>-<name>`, where the prefix is [`checkout_prefix`] of the
//! checkout's folder. Two equal names fail with
//! [`ManifestProblem::NameClash`], and a postgres service whose merged name
//! leaves its group role no room fails with
//! [`ManifestProblem::PostgresNameTooLong`]. The merged manifest's
//! [`FormerDatabases`] name the databases that its postgres services had
//! under their bare names. Each process of the merged
//! manifest has an absolute `cwd`, so it runs in its own checkout.
//!
//! The workspace manifest is trusted as the person's own, because only
//! the person writes `<workspace>/`: mxv copies the file there, and a
//! sandbox that runs agents in the checkout must not let them write the
//! workspace's directory. Its `disposable` globs then count like the
//! config file's, which [`Workspace::manifest_trusted`] decides. A file
//! that is a symbolic link, or a hard link of another file, could be the
//! repository's, so it is read but not trusted. A record whose checkout
//! holds the workspace manifest's path has none, as
//! [`Workspace::checkout_holds_manifest_file`] reports.
//! [`ManifestInputs`] names the files, for a tool that reads them as
//! separate inputs even when the workspace manifest wins.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest::{
    FormerDatabases, HostSource, Joined, Manifest, ManifestError, ManifestProblem, Secret, Task,
    TaskName,
};
use crate::name::MOST_NAME_BYTES;
use crate::needs::Holder;
use crate::record::{Checkout, Workspace};
use crate::service::native::postgres::most_service_bytes;
use crate::service::{Service, ServiceKind};

mod mysql;
mod other_units;
#[cfg(test)]
mod tests;

/// Which file a workspace's manifest comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestSource {
    /// The workspace manifest at `<workspace>/mxv.toml`.
    Workspace,
    /// The `mxv.toml` at the root of the workspace's checkout.
    Repository,
    /// The workspace has several checkouts, and merges the workspace
    /// manifest and each checkout's `mxv.toml`.
    Merged,
    /// Neither file exists, so the workspace is bare.
    None,
}

/// The manifest files of a workspace that exist, as separate inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestInputs {
    /// The workspace manifest, when it exists.
    pub workspace: Option<PathBuf>,
    /// The checkout's `mxv.toml`, when it exists, for a workspace with one
    /// checkout or for the checkout that the inputs were asked for.
    pub repository: Option<PathBuf>,
    /// For a workspace with several checkouts, the `mxv.toml` of each
    /// checkout that has one, in the record's order. It is empty for a
    /// workspace with one checkout.
    pub checkouts: Vec<PathBuf>,
    /// Whether the workspace has several checkouts, so it merges its files.
    pub merged: bool,
}

impl ManifestInputs {
    /// Returns which file the workspace reads: for a workspace with one
    /// checkout, the workspace manifest when it exists, or else the
    /// checkout's `mxv.toml`, or else none; for a workspace with several
    /// checkouts, the merge of every file, or none when no file exists.
    #[must_use]
    pub fn source(&self) -> ManifestSource {
        if self.merged {
            if self.workspace.is_some() || !self.checkouts.is_empty() {
                ManifestSource::Merged
            } else {
                ManifestSource::None
            }
        } else if self.workspace.is_some() {
            ManifestSource::Workspace
        } else if self.repository.is_some() {
            ManifestSource::Repository
        } else {
            ManifestSource::None
        }
    }

    /// Returns the path of the first file that the workspace reads, or
    /// `None` when it reads none. For a merged manifest, it is the
    /// workspace manifest when it exists, or else the first checkout's
    /// file, and [`ManifestInputs::files`] names every file.
    #[must_use]
    pub fn chosen(&self) -> Option<&Path> {
        if self.merged {
            return self
                .workspace
                .as_deref()
                .or_else(|| self.checkouts.first().map(PathBuf::as_path));
        }
        self.workspace.as_deref().or(self.repository.as_deref())
    }

    /// Returns every file that the workspace reads: the one file of a
    /// workspace with one checkout, or every file of a merged manifest.
    #[must_use]
    pub fn files(&self) -> Vec<&Path> {
        if self.merged {
            self.workspace
                .as_deref()
                .into_iter()
                .chain(self.checkouts.iter().map(PathBuf::as_path))
                .collect()
        } else {
            self.chosen().into_iter().collect()
        }
    }
}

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

/// Returns the prefix of the names that the `mxv.toml` of the checkout
/// whose folder is `folder` declares, in a workspace with several
/// checkouts: the folder name in lower case, with each character other
/// than an ASCII letter, a digit, `-` or `_` written as `-`. The folder
/// `Web.App` has the prefix `web-app`.
#[must_use]
pub fn checkout_prefix(folder: &str) -> String {
    folder
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Returns the name that `name`, declared by the manifest of a checkout
/// with the prefix `prefix`, has in a merged manifest.
#[must_use]
pub fn prefixed(prefix: &str, name: &str) -> String {
    format!("{prefix}-{name}")
}

/// Reports whether something is at `path`, without following a symbolic
/// link, so a link that leads nowhere still counts and fails when it is
/// read, instead of letting the next file take its place.
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The names that a merged manifest holds so far, each with the file that
/// declares it, for finding a clash.
#[derive(Default)]
struct Declared {
    /// The processes and containers.
    units: BTreeMap<String, PathBuf>,
    /// The ports.
    ports: BTreeMap<String, PathBuf>,
    /// The volumes, which phase names after the workspace alone, so two
    /// files that mount one name would share the volume's data.
    volumes: BTreeMap<String, PathBuf>,
    /// The services, which keep their names in a merged manifest, with
    /// the first file that declares each.
    services: BTreeMap<String, (Service, PathBuf)>,
    /// The extra host names, which keep their names in a merged manifest,
    /// because the proxy serves each name once.
    hosts: BTreeMap<String, PathBuf>,
    /// The prefix of the unit names that the host keeps for itself.
    unit_prefix: String,
}

impl Declared {
    /// Adds the names of `manifest`, read from `path`, or fails on the
    /// first name that another file declares or that is longer than a
    /// manifest name may be. Containers of one file may share a volume.
    fn add(&mut self, manifest: &Manifest, path: &Path) -> Result<(), ManifestError> {
        let units = manifest.processes.keys().chain(manifest.containers.keys());
        declare(&mut self.units, units, path, &self.unit_prefix)?;
        declare(
            &mut self.ports,
            manifest.ports.iter(),
            path,
            &self.unit_prefix,
        )?;
        let volumes: BTreeSet<&String> = manifest
            .containers
            .values()
            .flat_map(|container| container.volumes.keys())
            .collect();
        declare(
            &mut self.volumes,
            volumes.into_iter(),
            path,
            &self.unit_prefix,
        )?;
        self.add_hosts(manifest, path)?;
        self.add_services(manifest, path)
    }

    /// Adds the extra host names of the units of `manifest`, read from
    /// `path`, or fails on the first name that another file lists.
    fn add_hosts(&mut self, manifest: &Manifest, path: &Path) -> Result<(), ManifestError> {
        let processes = manifest
            .processes
            .values()
            .flat_map(|process| &process.hosts);
        let containers = manifest
            .containers
            .values()
            .flat_map(|container| &container.hosts);
        for host in processes.chain(containers) {
            if let Some(other) = self.hosts.get(host) {
                return Err(ManifestError {
                    path: path.to_path_buf(),
                    line: None,
                    problem: ManifestProblem::NameClash {
                        name: host.clone(),
                        other: other.clone(),
                    },
                });
            }
            self.hosts.insert(host.clone(), path.to_path_buf());
        }
        Ok(())
    }

    /// Adds the services of `manifest`, read from `path`. A service that
    /// another file declares the same way is the same service, and one
    /// that another file declares differently fails with a name clash, as
    /// does a table or queue that two services declare differently.
    fn add_services(&mut self, manifest: &Manifest, path: &Path) -> Result<(), ManifestError> {
        let failure = |problem| ManifestError {
            path: path.to_path_buf(),
            line: None,
            problem,
        };
        for (name, service) in &manifest.services {
            match self.services.get(name) {
                Some((other, other_path)) if other != service => {
                    return Err(failure(ManifestProblem::NameClash {
                        name: name.clone(),
                        other: other_path.clone(),
                    }));
                }
                Some(_) => {}
                None => {
                    self.services
                        .insert(name.clone(), (service.clone(), path.to_path_buf()));
                }
            }
        }
        let services: BTreeMap<String, Service> = self
            .services
            .iter()
            .map(|(name, (service, _))| (name.clone(), service.clone()))
            .collect();
        crate::service::check_resources(&services).map_err(|clash| {
            failure(ManifestProblem::ServiceClash {
                name: clash.name.clone(),
                message: format!(
                    "the services `{}` and `{}` of the workspace's manifests declare the {what} `{}` differently, and the workspace's backend holds one {what} of each name",
                    clash.first,
                    clash.second,
                    clash.name,
                    what = clash.what
                ),
            })
        })
    }
}

/// Adds each of `added`, declared by the file `path`, to `names`, or fails
/// on the first name that `names` already holds or that is longer than a
/// manifest name may be.
fn declare<'a>(
    names: &mut BTreeMap<String, PathBuf>,
    added: impl Iterator<Item = &'a String>,
    path: &Path,
    unit_prefix: &str,
) -> Result<(), ManifestError> {
    let failure = |problem| ManifestError {
        path: path.to_path_buf(),
        line: None,
        problem,
    };
    for name in added {
        if name.len() > MOST_NAME_BYTES {
            return Err(failure(ManifestProblem::Invalid {
                message: format!(
                    "the merged name `{name}` is longer than {MOST_NAME_BYTES} bytes, so give its checkout a shorter folder name with `--as`"
                ),
            }));
        }
        // A checkout folder named `mxv`, or the host's name, would prefix
        // its names with a reserved prefix.
        if let Some(prefix) = crate::manifest::reserved_prefix(name, unit_prefix) {
            return Err(failure(ManifestProblem::Invalid {
                message: format!(
                    "the merged name {}, so give its checkout another folder name with `--as`",
                    crate::manifest::reserved_message(name, prefix)
                ),
            }));
        }
        if let Some(other) = names.get(name) {
            return Err(failure(ManifestProblem::NameClash {
                name: name.clone(),
                other: other.clone(),
            }));
        }
        names.insert(name.clone(), path.to_path_buf());
    }
    Ok(())
}

/// Moves the units, ports and warnings of `from` into `into`, with each
/// process's `cwd`, its `starmap` file and each write path of its
/// permissions other than `$STATE` made absolute below `root`, and each
/// process declared by `holder`, the file that `from` was read from.
fn absorb(into: &mut Manifest, from: Manifest, root: &Path, holder: &Holder) {
    for (name, mut process) in from.processes {
        process.cwd = if process.cwd == Path::new(".") {
            root.to_path_buf()
        } else {
            root.join(&process.cwd)
        };
        process.starmap = process.starmap.map(|starmap| root.join(starmap));
        if let Some(permissions) = &mut process.permissions {
            permissions.write = permissions
                .write
                .iter()
                .map(|path| {
                    if path == crate::manifest::STATE {
                        path.clone()
                    } else {
                        root.join(path).display().to_string()
                    }
                })
                .collect();
        }
        into.declared_by.insert(name.clone(), holder.clone());
        into.processes.insert(name, process);
    }
    into.containers.extend(from.containers);
    into.ports.extend(from.ports);
    into.routes.extend(from.routes);
    // `Declared::add` has checked that a service of one name is declared
    // the same way in every file.
    for (name, service) in from.services {
        into.services.entry(name).or_insert(service);
    }
    into.warnings.extend(from.warnings);
    // Each file's needs are held by their own file, so no two collide.
    into.needs.extend(from.needs);
    // Each file's secret sources are held by their own file too, so a
    // checkout's table reaches only its own units.
    into.secret_sources.extend(from.secret_sources);
    // Only the workspace manifest keeps its deployed tables, because
    // `held_by` drops a checkout's.
    into.deployed.extend(from.deployed);
}

/// Returns the holder of the needs of `checkout`'s own `mxv.toml`: the
/// checkout's folder in the workspace.
fn holder_of(checkout: &Checkout) -> Holder {
    Holder::Checkout(checkout.path.file_name().map_or_else(
        || checkout.name.clone(),
        |folder| folder.to_string_lossy().into_owned(),
    ))
}

impl Workspace {
    /// Returns the path of the workspace manifest, `<workspace>/mxv.toml`,
    /// whether or not it exists.
    #[must_use]
    pub fn manifest_file(&self) -> PathBuf {
        self.path.join(&*self.names.file)
    }

    /// Reports whether the workspace has more than one checkout, so it
    /// reads a merged manifest whose checkouts' names carry a prefix.
    #[must_use]
    pub fn has_several_checkouts(&self) -> bool {
        self.checkouts.len() > 1
    }

    /// Returns the checkout whose `mxv.toml` a workspace with one checkout
    /// reads, and that the paths of either manifest are relative to: the
    /// first checkout.
    #[must_use]
    pub fn manifest_checkout(&self) -> Option<&Checkout> {
        self.checkouts.first()
    }

    /// Returns the directory that the paths of the workspace manifest are
    /// relative to: the workspace's directory for a workspace with several
    /// checkouts, or else the checkout, or else the workspace's directory.
    #[must_use]
    pub fn manifest_root(&self) -> &Path {
        if self.has_several_checkouts() {
            return &self.path;
        }
        self.manifest_checkout()
            .map_or(self.path.as_path(), |checkout| checkout.path.as_path())
    }

    /// Returns the workspace manifest's path when it exists and no
    /// checkout holds it.
    fn workspace_manifest_input(&self) -> Option<PathBuf> {
        Some(self.manifest_file())
            .filter(|path| exists(path) && !self.checkout_holds_manifest_file())
    }

    /// Returns the workspace's manifest files that exist, for `checkout`,
    /// or for [`Workspace::manifest_checkout`] when `checkout` is `None`.
    /// For a workspace with several checkouts, it also names each
    /// checkout's file in [`ManifestInputs::checkouts`].
    #[must_use]
    pub fn manifest_inputs_for(&self, checkout: Option<&Checkout>) -> ManifestInputs {
        let workspace = self.workspace_manifest_input();
        let repository = checkout
            .or_else(|| self.manifest_checkout())
            .map(|checkout| checkout.path.join(&*self.names.file))
            .filter(|path| exists(path));
        let merged = self.has_several_checkouts();
        let checkouts = if merged {
            self.checkouts
                .iter()
                .map(|checkout| checkout.path.join(&*self.names.file))
                .filter(|path| exists(path))
                .collect()
        } else {
            Vec::new()
        };
        ManifestInputs {
            workspace,
            repository,
            checkouts,
            merged,
        }
    }

    /// Reports whether the workspace manifest is the person's own: it
    /// exists, no checkout holds its path, and it is a regular file with
    /// no other hard link, so no repository can have written it. Only a
    /// trusted workspace manifest's `disposable` globs are deleted without
    /// asking.
    #[must_use]
    pub fn manifest_trusted(&self) -> bool {
        if self.checkout_holds_manifest_file() {
            return false;
        }
        fs::symlink_metadata(self.manifest_file()).is_ok_and(|metadata| {
            metadata.file_type().is_file() && crate::disk::links(&metadata) == 1
        })
    }

    /// Returns the workspace's manifest files that exist, as separate
    /// inputs.
    #[must_use]
    pub fn manifest_inputs(&self) -> ManifestInputs {
        self.manifest_inputs_for(None)
    }

    /// Returns the manifest that the workspace reads, as the module docs
    /// describe, or `None` when the workspace is bare.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file, which never falls back to
    /// another one, and for a workspace with several checkouts, a
    /// [`ManifestProblem::NameClash`] or a name that is too long.
    pub fn manifest(&self) -> Result<Option<Manifest>, ManifestError> {
        self.manifest_for(None)
    }

    /// Returns the manifest that `checkout` reads as [`Workspace::manifest`]
    /// does, or that [`Workspace::manifest_checkout`] reads when `checkout`
    /// is `None`, with its paths checked against that checkout. In a
    /// workspace with several checkouts, it returns the checkout's own
    /// `mxv.toml`, with its names and paths as written, for a `checkout`,
    /// and the merged manifest for `None`.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of the chosen file.
    pub fn manifest_for(
        &self,
        checkout: Option<&Checkout>,
    ) -> Result<Option<Manifest>, ManifestError> {
        if self.has_several_checkouts() {
            return match checkout {
                Some(checkout) => Manifest::read_as(&checkout.path, &self.names),
                None => self.merged_manifest(),
            };
        }
        let checkout = checkout.or_else(|| self.manifest_checkout());
        let inputs = self.manifest_inputs_for(checkout);
        let Some(path) = inputs.chosen() else {
            return Ok(None);
        };
        let root = checkout.map_or(self.path.as_path(), |checkout| checkout.path.as_path());
        let manifest = Manifest::read_file_as(path, root, &Joined::default(), &self.names)?;
        // The checkout's own file holds its needs under the checkout's
        // folder, and the workspace manifest's stay under the workspace.
        let manifest = match (manifest, checkout) {
            (Some(manifest), Some(checkout)) if inputs.workspace.as_deref() != Some(path) => Some(
                mysql::own(manifest.held_by(holder_of(checkout)), &checkout.name, path)?,
            ),
            (manifest, _) => manifest
                .map(|manifest| mysql::named(manifest, path))
                .transpose()?,
        };
        // A linked workspace manifest may be a repository's, so it marks
        // no provider deployed.
        let manifest = match manifest {
            Some(mut manifest)
                if inputs.workspace.as_deref() == Some(path) && !self.manifest_trusted() =>
            {
                crate::manifest::deployed::drop_untrusted(&mut manifest, path);
                Some(manifest)
            }
            manifest => manifest,
        };
        let manifest = manifest
            .map(|mut manifest| {
                let others = other_units::Others {
                    checkouts: &BTreeMap::new(),
                    deployed: manifest.deployed.keys().cloned().collect(),
                };
                other_units::resolve(&mut manifest, path, None, &others).map(|()| manifest)
            })
            .transpose()?;
        self.check_deployed(manifest)
    }

    /// Returns `manifest` once no deployed table of it names the folder of
    /// one of the workspace's checkouts, with a warning for each consumer
    /// key of a table that names no process.
    ///
    /// # Errors
    ///
    /// Returns the error of [`crate::manifest::deployed::check_folders`].
    fn check_deployed(
        &self,
        mut manifest: Option<Manifest>,
    ) -> Result<Option<Manifest>, ManifestError> {
        if let Some(manifest) = &mut manifest {
            let checkouts: Vec<(String, std::path::PathBuf)> = self
                .checkouts
                .iter()
                .filter_map(|checkout| {
                    checkout.path.file_name().map(|folder| {
                        (folder.to_string_lossy().into_owned(), checkout.path.clone())
                    })
                })
                .collect();
            let folders: Vec<String> = checkouts.iter().map(|(folder, _)| folder.clone()).collect();
            crate::manifest::deployed::check_folders(manifest, &folders)?;
            crate::manifest::deployed::warn_unknown_consumers(manifest, &checkouts);
        }
        Ok(manifest)
    }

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
            let tasks = manifest.renamed(&|name| prefixed(&prefix, name)).tasks;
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

    /// Returns the text that scopes a person's approval of this workspace's
    /// check commands: the repositories of its checkouts, in order of path.
    #[must_use]
    pub fn approval_scope(&self) -> String {
        let mut sources: Vec<String> = self
            .checkouts
            .iter()
            .map(|checkout| checkout.source.display().to_string())
            .collect();
        sources.sort();
        sources.join("\n")
    }

    /// Returns each secret that the workspace's manifest files declare,
    /// with the directory its check runs in, in name order. A workspace
    /// with several checkouts reads the workspace manifest and each
    /// checkout's own `mxv.toml`, and a secret that two files declare
    /// with the same check and sign-in command appears once. A name that
    /// two files declare with different commands is an error.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file.
    pub fn secrets(&self) -> Result<Vec<(String, Secret, PathBuf)>, ManifestError> {
        let mut found: Vec<(String, Secret, PathBuf)> = Vec::new();
        for (manifest, dir) in self.secret_files()? {
            for (name, secret) in manifest.secrets {
                match found.iter().find(|(known, _, _)| *known == name) {
                    None => found.push((name, secret, dir.clone())),
                    Some((_, known, _)) if *known == secret => {}
                    Some(_) => {
                        return Err(ManifestError {
                            path: dir,
                            line: None,
                            problem: ManifestProblem::Invalid {
                                message: format!(
                                    "the secret {name} is declared with different commands in two manifests"
                                ),
                            },
                        });
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(found)
    }

    /// Returns each `[secrets.*]` table with a source that the workspace's
    /// manifest files declare, with the path of its file, in name
    /// order, as [`Workspace::secrets`] reads the files. A table that two
    /// files declare with the same source appears once, and a name that
    /// two files give different sources appears once for each, because
    /// each checkout's table applies to its own units.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file.
    pub fn secret_sources(&self) -> Result<Vec<(String, HostSource, PathBuf)>, ManifestError> {
        let mut found: Vec<(String, HostSource, PathBuf)> = Vec::new();
        for (manifest, dir) in self.secret_files()? {
            for (name, source) in manifest.secret_sources.into_values().flatten() {
                if !found
                    .iter()
                    .any(|(known, same, _)| *known == name && *same == source)
                {
                    found.push((name, source, dir.join(&*self.names.file)));
                }
            }
        }
        found.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Ok(found)
    }

    /// Returns the manifest files that declare the workspace's secrets,
    /// each with its directory: the workspace manifest and each
    /// checkout's own `mxv.toml` of a workspace with several checkouts,
    /// and the one manifest of any other.
    fn secret_files(&self) -> Result<Vec<(Manifest, PathBuf)>, ManifestError> {
        let mut files: Vec<(Manifest, PathBuf)> = Vec::new();
        if self.has_several_checkouts() {
            if let Some(manifest) = self.workspace_manifest()? {
                files.push((manifest, self.path.clone()));
            }
            for checkout in &self.checkouts {
                if let Some(manifest) = Manifest::read_as(&checkout.path, &self.names)? {
                    files.push((manifest, checkout.path.clone()));
                }
            }
        } else if let Some(manifest) = self.manifest()? {
            files.push((manifest, self.manifest_root().to_path_buf()));
        }
        Ok(files)
    }

    /// Returns the workspace manifest alone, with its paths checked
    /// against [`Workspace::manifest_root`] and, for a workspace with
    /// several checkouts, against the names that the checkouts' own
    /// `mxv.toml` files declare, or `None` when it does not exist or a
    /// checkout holds it.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of the workspace manifest, or, for a
    /// workspace with several checkouts, of the first checkout manifest
    /// that cannot be read, whose `path` is that checkout's file.
    pub fn workspace_manifest(&self) -> Result<Option<Manifest>, ManifestError> {
        let Some(path) = self.workspace_manifest_input() else {
            return Ok(None);
        };
        let mut joined = Joined::default();
        if self.has_several_checkouts() {
            // A checkout's file that does not parse fails this read with
            // its own error, as it fails the merged manifest, so both reads
            // check the workspace manifest against the same names.
            for read in self.renamed_checkout_manifests() {
                let (_, renamed) = read?;
                joined.add(&renamed);
            }
            self.join_checkouts(&mut joined);
        }
        Manifest::read_file_as(&path, self.manifest_root(), &joined, &self.names)
    }

    /// Returns each checkout's own `mxv.toml` that exists, with its names
    /// prefixed, and the checkout, in the record's order, or the error of
    /// a file that cannot be read or whose prefixed postgres service is
    /// too long.
    fn renamed_checkout_manifests(&self) -> Vec<Result<(&Checkout, Manifest), ManifestError>> {
        self.checkouts
            .iter()
            .filter_map(
                |checkout| match Manifest::read_as(&checkout.path, &self.names) {
                    Ok(Some(own)) => {
                        let prefix = checkout_prefix(&checkout.name);
                        let renamed = own.renamed(&|name| prefixed(&prefix, name));
                        let file = checkout.path.join(&*self.names.file);
                        Some(self.check_postgres_names(checkout, renamed).and_then(
                            |(checkout, renamed)| {
                                let renamed =
                                    mysql::renamed(renamed, &checkout.name, &prefix, &file)?;
                                Ok((checkout, renamed))
                            },
                        ))
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                },
            )
            .collect()
    }

    /// Returns `renamed`, the renamed manifest of `checkout`, or the error
    /// of its first postgres service whose merged name is longer than
    /// [`most_service_bytes`], so its group role would pass PostgreSQL's
    /// limit.
    fn check_postgres_names<'a>(
        &self,
        checkout: &'a Checkout,
        renamed: Manifest,
    ) -> Result<(&'a Checkout, Manifest), ManifestError> {
        let long = renamed.services.iter().find(|(name, service)| {
            service.kind == ServiceKind::Postgres && name.len() > most_service_bytes()
        });
        match long {
            Some((service, _)) => Err(ManifestError {
                path: checkout.path.join(&*self.names.file),
                line: None,
                problem: ManifestProblem::PostgresNameTooLong {
                    checkout: checkout.name.clone(),
                    service: service.clone(),
                },
            }),
            None => Ok((checkout, renamed)),
        }
    }

    /// Returns the merged manifest of a workspace with several checkouts,
    /// or `None` when no file exists.
    fn merged_manifest(&self) -> Result<Option<Manifest>, ManifestError> {
        self.merged_from(None)
    }

    /// Returns the merged manifest that the workspace, which has several
    /// checkouts, would read with `text` as its workspace manifest, read
    /// from the checkouts as they are on disk. It checks a workspace
    /// manifest before it is written, so a manifest that clashes or that
    /// refers to a name no file declares is never installed.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspace::manifest`].
    pub fn merged_manifest_with(&self, text: &str) -> Result<Manifest, ManifestError> {
        self.merged_from(Some(text))?.ok_or_else(|| ManifestError {
            path: self.manifest_file(),
            line: None,
            problem: ManifestProblem::Invalid {
                message: "the merged manifest is empty".to_owned(),
            },
        })
    }

    /// Adds the folder of each of the workspace's checkouts to `joined`.
    fn join_checkouts(&self, joined: &mut Joined) {
        for checkout in &self.checkouts {
            if let Some(folder) = checkout.path.file_name() {
                joined.add_checkout(&folder.to_string_lossy());
            }
        }
    }

    /// Returns the merged manifest with `text`, when it is given, in place
    /// of the workspace manifest's file.
    fn merged_from(&self, text: Option<&str>) -> Result<Option<Manifest>, ManifestError> {
        let mut checkouts = Vec::new();
        let mut joined = Joined::default();
        for read in self.renamed_checkout_manifests() {
            let (checkout, renamed) = read?;
            joined.add(&renamed);
            checkouts.push((checkout.path.join(&*self.names.file), checkout, renamed));
        }
        self.join_checkouts(&mut joined);
        let own_units = other_units::own_units(&joined.checkouts, &checkouts);
        let shared = match (text, self.workspace_manifest_input()) {
            (Some(text), _) => {
                let path = self.manifest_file();
                let manifest =
                    Manifest::parse_at_as(text, &path, &self.path, &joined, &self.names)?;
                Some((path, manifest))
            }
            (None, Some(path)) => Manifest::read_file_as(&path, &self.path, &joined, &self.names)?
                .map(|mut manifest| {
                    // A linked workspace manifest may be a repository's,
                    // so it marks no provider deployed.
                    if !self.manifest_trusted() {
                        crate::manifest::deployed::drop_untrusted(&mut manifest, &path);
                    }
                    (path, manifest)
                }),
            (None, None) => None,
        };
        let mut shared = shared;
        let others = other_units::Others {
            checkouts: &own_units,
            deployed: shared
                .iter()
                .flat_map(|(_, shared)| shared.deployed.keys().cloned())
                .collect(),
        };
        if let Some((path, manifest)) = &mut shared {
            other_units::resolve(manifest, path, None, &others)?;
        }
        let mut declared = Declared {
            unit_prefix: self.names.unit_prefix.clone().into_owned(),
            ..Declared::default()
        };
        let mut merged: Option<Manifest> = None;
        // Each checkout's name, prefix and renamed services, from which the
        // former databases follow.
        let mut own_services: Vec<(String, String, BTreeMap<String, Service>)> = Vec::new();
        if let Some((path, manifest)) = shared {
            declared.add(&manifest, &path)?;
            let into = merged.insert(emptied(&manifest));
            // The workspace manifest's own globs stay, relative to the
            // workspace's directory.
            into.disposable.clone_from(&manifest.disposable);
            into.clone_on_new.clone_from(&manifest.clone_on_new);
            absorb(into, manifest, &self.path, &Holder::Workspace);
        }
        for (path, checkout, mut renamed) in checkouts {
            let own = checkout_prefix(&checkout.name);
            other_units::resolve(&mut renamed, &path, Some(&own), &others)?;
            declared.add(&renamed, &path)?;
            let into = merged.get_or_insert_with(|| emptied(&renamed));
            own_services.push((
                checkout.name.clone(),
                checkout_prefix(&checkout.name),
                renamed.services.clone(),
            ));
            let holder = holder_of(checkout);
            absorb(
                into,
                renamed.held_by(holder.clone()),
                &checkout.path,
                &holder,
            );
        }
        if let Some(merged) = &mut merged {
            merged.former_databases = FormerDatabases::of(
                &merged.services,
                own_services
                    .iter()
                    .map(|(name, prefix, own)| (name.as_str(), prefix.as_str(), own)),
            );
            crate::manifest::check_labels(&merged.routes).map_err(|message| ManifestError {
                path: self.manifest_file(),
                line: None,
                problem: ManifestProblem::Invalid { message },
            })?;
            other_units::check_cycle(merged, &self.manifest_file())?;
        }
        let merged = merged
            .map(|merged| mysql::named(merged, &self.manifest_file()))
            .transpose()?;
        self.check_deployed(merged)
    }
}

/// Returns `manifest` without its units, ports, globs and warnings, as the
/// start of a merged manifest.
fn emptied(manifest: &Manifest) -> Manifest {
    let mut empty = manifest.clone();
    empty.processes.clear();
    empty.containers.clear();
    empty.ports.clear();
    empty.routes.clear();
    empty.services.clear();
    empty.tasks.clear();
    empty.secrets.clear();
    empty.secret_sources.clear();
    empty.warnings.clear();
    empty.needs.clear();
    empty.deployed.clear();
    empty.former_databases = FormerDatabases::default();
    empty.declared_by.clear();
    empty.disposable.clear();
    empty.clone_on_new.clear();
    empty
}
