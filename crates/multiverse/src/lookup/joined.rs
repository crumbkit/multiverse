//! The merged manifest of a workspace with several checkouts: the workspace
//! manifest and each checkout's own `mxv.toml`, joined into one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{holder_of, mysql, other_units};
use crate::manifest::{FormerDatabases, Joined, Manifest, ManifestError, ManifestProblem};
use crate::name::MOST_NAME_BYTES;
use crate::needs::Holder;
use crate::record::Workspace;
use crate::service::Service;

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
    /// Adds the names of `manifest`, read from `path`, as `merged` gives
    /// them for the merged manifest, or fails on the first name that
    /// another file declares or that is longer than a
    /// manifest name may be. Containers of one file may share a volume.
    fn add(
        &mut self,
        manifest: &Manifest,
        merged: &dyn Fn(&str) -> String,
        path: &Path,
    ) -> Result<(), ManifestError> {
        let units = manifest.processes.keys().chain(manifest.containers.keys());
        let units = units.map(|unit| merged(unit.as_str()));
        declare(&mut self.units, units, path, &self.unit_prefix)?;
        let ports = manifest.ports.iter().map(|port| merged(port));
        declare(&mut self.ports, ports, path, &self.unit_prefix)?;
        let volumes: BTreeSet<&String> = manifest
            .containers
            .values()
            .flat_map(|container| container.volumes.keys())
            .collect();
        let volumes = volumes.into_iter().map(|volume| merged(volume));
        declare(&mut self.volumes, volumes, path, &self.unit_prefix)?;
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
fn declare(
    names: &mut BTreeMap<String, PathBuf>,
    added: impl Iterator<Item = String>,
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
        if let Some(prefix) = crate::manifest::reserved_prefix(&name, unit_prefix) {
            return Err(failure(ManifestProblem::Invalid {
                message: format!(
                    "the merged name {}, so give its checkout another folder name with `--as`",
                    crate::manifest::reserved_message(&name, prefix)
                ),
            }));
        }
        if let Some(other) = names.get(&name) {
            let other = other.clone();
            return Err(failure(ManifestProblem::NameClash { name, other }));
        }
        names.insert(name, path.to_path_buf());
    }
    Ok(())
}

/// Moves the units, ports and warnings of `from` into `into`, with each
/// process's `cwd`, its `starmap` file and each write path of its
/// permissions other than `$STATE` made absolute below `root`.
fn absorb(into: &mut Manifest, from: Manifest, root: &Path) {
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
        into.processes.insert(name, process);
    }
    into.declared_by.extend(from.declared_by);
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

impl Workspace {
    /// Returns the merged manifest of a workspace with several checkouts,
    /// or `None` when no file exists.
    pub(super) fn merged_manifest(&self) -> Result<Option<Manifest>, ManifestError> {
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

    /// Returns the merged manifest with `text`, when it is given, in place
    /// of the workspace manifest's file.
    fn merged_from(&self, text: Option<&str>) -> Result<Option<Manifest>, ManifestError> {
        let mut checkouts = Vec::new();
        let mut joined = Joined::default();
        for read in self.own_files() {
            let own = read?;
            joined.add_merged(&own.manifest, &|name| own.merged(name));
            checkouts.push(own);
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
            other_units::check(manifest, path, &others)?;
            other_units::resolve(manifest, &others);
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
            declared.add(&manifest, &str::to_owned, &path)?;
            let into = merged.insert(emptied(&manifest));
            // The workspace manifest's own globs stay, relative to the
            // workspace's directory.
            into.disposable.clone_from(&manifest.disposable);
            into.clone_on_new.clone_from(&manifest.clone_on_new);
            absorb(into, manifest.held_by(Holder::Workspace), &self.path);
        }
        for own in checkouts {
            other_units::check(&own.manifest, &own.path, &others)?;
            declared.add(&own.manifest, &|name| own.merged(name), &own.path)?;
            let mut renamed = own.units_merged()?;
            other_units::resolve(&mut renamed, &others);
            let into = merged.get_or_insert_with(|| emptied(&renamed));
            let checkout = own.checkout;
            own_services.push((checkout.name.clone(), own.prefix, renamed.services.clone()));
            absorb(into, renamed.held_by(holder_of(checkout)), &checkout.path);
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
    empty.disposable.clear();
    empty.clone_on_new.clear();
    empty
}
