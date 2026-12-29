//! The renaming of a checkout's own manifest in a workspace with several
//! checkouts, and the databases that its postgres services had before.
//!
//! Each process, container, port and volume of a checkout's file takes
//! the prefix of the checkout's folder, as `Manifest::units_renamed` says. Of
//! its services, only a postgres or mysql service takes the prefix, since
//! its database belongs to one app; every other kind's resources are
//! shared by name in the workspace's backend. A postgres or mysql service
//! that the workspace manifest declares keeps its name, which is how two
//! apps share one database on purpose. A mysql service's database has the
//! prefix from the workspace's first checkout on, as
//! [`Manifest::mysql_prefix`] gives it, so it is never renamed.
//!
//! Before mxv gave a checkout's postgres service its prefix, and in a
//! workspace with one checkout, the database had the bare service name.
//! [`FormerDatabases`] names each such database, so `mxv-provision`
//! renames it once and the data stays with its app, as
//! `crate::provision` describes. It decides from the manifests as they
//! are now, and records nothing about which checkout used a database.
//! So a database whose service a checkout added later also declares is
//! renamed for none of them, even when only the first checkout used it,
//! and a database that the workspace manifest stops declaring goes to the
//! one checkout that declares a postgres service of the same name, even
//! when several apps used it.

use std::collections::{BTreeMap, BTreeSet};

use phase::AppName;

use super::env_value::Part;
use super::{EnvValue, Joined, Manifest, Permissions, Process, Ready, ReadyCheck};
use crate::phase_plan::{Unrunnable, app_name};
use crate::service::{Service, ServiceKind};

/// The databases that the postgres services of a merged manifest had under
/// their bare names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FormerDatabases {
    /// Each database that `mxv-provision` renames, by its prefixed name,
    /// with its bare name: one checkout alone declared the service, and
    /// no service of the merged manifest has the bare name.
    pub renamed: BTreeMap<String, String>,
    /// Each bare name whose postgres service several checkouts declare.
    /// Its database may hold the data of any of them, and no process uses
    /// it any more. mxv cannot tell whose data it holds, so it renames it
    /// for none of them.
    pub shared: BTreeMap<String, SharedDatabase>,
}

/// A database whose bare name several checkouts' postgres services
/// declare.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SharedDatabase {
    /// The checkouts that declared the service, in the record's order.
    pub checkouts: Vec<String>,
    /// The database that each of them has now, in the same order.
    pub databases: Vec<String>,
}

impl FormerDatabases {
    /// Returns the former databases of a merged manifest whose services are
    /// `services`, from `checkouts`: each checkout's name, its prefix and
    /// the services of its renamed manifest.
    pub(crate) fn of<'a>(
        services: &BTreeMap<String, Service>,
        checkouts: impl IntoIterator<Item = (&'a str, &'a str, &'a BTreeMap<String, Service>)>,
    ) -> Self {
        let mut declared: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (checkout, prefix, own) in checkouts {
            for (name, service) in own {
                let bare = name
                    .strip_prefix(prefix)
                    .and_then(|rest| rest.strip_prefix('-'));
                if let (ServiceKind::Postgres, Some(bare)) = (service.kind, bare) {
                    declared
                        .entry(bare.to_owned())
                        .or_default()
                        .push((checkout.to_owned(), name.clone()));
                }
            }
        }
        let mut former = Self::default();
        for (bare, by) in declared {
            // A database that a service of the merged manifest still has
            // keeps its name and its data.
            if services.contains_key(&bare) {
                continue;
            }
            if let [(_, new)] = by.as_slice() {
                former.renamed.insert(new.clone(), bare);
            } else {
                let (checkouts, databases) = by.into_iter().unzip();
                former.shared.insert(
                    bare,
                    SharedDatabase {
                        checkouts,
                        databases,
                    },
                );
            }
        }
        former
    }
}

impl EnvValue {
    /// Returns the value with each placeholder's port renamed by `rename`,
    /// and its text written again to match, with each literal brace
    /// doubled.
    fn renamed(&self, rename: &dyn Fn(&str) -> String) -> Self {
        let mut text = String::new();
        let parts = self
            .parts
            .iter()
            .map(|part| match part {
                Part::Text(literal) => {
                    text.push_str(&literal.replace('{', "{{").replace('}', "}}"));
                    Part::Text(literal.clone())
                }
                Part::Port(port) => {
                    let port = rename(port);
                    text.push_str("{port.");
                    text.push_str(&port);
                    text.push('}');
                    Part::Port(port)
                }
            })
            .collect();
        Self { text, parts }
    }
}

impl Manifest {
    /// Returns the manifest with each postgres and mysql service renamed by
    /// `rename`, and the `needs` of its processes and tasks rewritten to
    /// match. Its units, ports and volumes keep their names.
    #[must_use]
    pub(crate) fn services_renamed(&self, rename: &dyn Fn(&str) -> String) -> Self {
        let databases: BTreeSet<&String> = self
            .services
            .iter()
            .filter(|(_, service)| {
                matches!(service.kind, ServiceKind::Postgres | ServiceKind::Mysql)
            })
            .map(|(name, _)| name)
            .collect();
        let service = |name: &String| {
            if databases.contains(name) {
                rename(name)
            } else {
                name.clone()
            }
        };
        let needs = |needs: &mut Vec<String>| *needs = needs.iter().map(service).collect();
        let mut renamed = self.clone();
        renamed.services = self
            .services
            .iter()
            .map(|(name, kept)| (service(name), kept.clone()))
            .collect();
        for process in renamed.processes.values_mut() {
            needs(&mut process.needs);
        }
        for task in renamed.tasks.values_mut() {
            needs(&mut task.needs);
        }
        renamed.mysql_prefix = None;
        renamed
    }

    /// Returns the manifest with each process, container and port renamed
    /// by `rename`, and every reference to them rewritten to match: a
    /// process's `ports` values, `listen`, `ready.port`, `{port.<name>}`
    /// placeholders and `depends_on`, and a container's published ports,
    /// `ready.port` and `depends_on`. Variable names keep their names, and
    /// a volume takes the prefix too. A workspace with several checkouts
    /// reads each checkout's manifest renamed this way, so two checkouts
    /// can declare the same name.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] for the first unit whose new name phase
    /// cannot run.
    pub(crate) fn units_renamed(
        &self,
        rename: &dyn Fn(&str) -> String,
    ) -> Result<Self, Unrunnable> {
        let ready = |ready: &Option<Ready>| {
            ready.as_ref().map(|ready| Ready {
                check: match &ready.check {
                    ReadyCheck::Port(port) => ReadyCheck::Port(rename(port)),
                    ReadyCheck::Log(pattern) => ReadyCheck::Log(pattern.clone()),
                },
                timeout: ready.timeout,
            })
        };
        let names = |names: &[String]| names.iter().map(|name| rename(name)).collect();
        let app = |unit: &AppName| app_name(&rename(unit.as_str()));
        let apps = |units: &[AppName]| units.iter().map(app).collect::<Result<Vec<_>, _>>();
        let processes = self
            .processes
            .iter()
            .map(|(name, process)| {
                let name = app(name)?;
                let renamed = Process {
                    argv: process.argv.clone(),
                    cwd: process.cwd.clone(),
                    env: process
                        .env
                        .iter()
                        .map(|(variable, value)| (variable.clone(), value.renamed(rename)))
                        .collect(),
                    ports: process
                        .ports
                        .iter()
                        .map(|(variable, port)| (variable.clone(), rename(port)))
                        .collect(),
                    listen: process.listen.as_deref().map(rename),
                    ready: ready(&process.ready),
                    depends_on: apps(&process.depends_on)?,
                    // The units of other checkouts keep their checkout's
                    // folder, which the merged manifest resolves.
                    other_units: process.other_units.clone(),
                    oneshot: process.oneshot,
                    permissions: process
                        .permissions
                        .as_ref()
                        .map(|permissions| {
                            Ok(Permissions {
                                write: permissions.write.clone(),
                                listen: permissions
                                    .listen
                                    .iter()
                                    .map(|port| rename(port))
                                    .collect(),
                                connect: permissions
                                    .connect
                                    .iter()
                                    .map(app)
                                    .collect::<Result<_, _>>()?,
                            })
                        })
                        .transpose()?,
                    needs: process.needs.clone(),
                    build: process.build.clone(),
                    gate: process.gate,
                    hosts: process.hosts.clone(),
                    starmap: process.starmap.clone(),
                };
                Ok((name, renamed))
            })
            .collect::<Result<_, _>>()?;
        let containers = self
            .containers
            .iter()
            .map(|(name, container)| {
                let name = app(name)?;
                let mut renamed = container.clone();
                for published in &mut renamed.ports {
                    published.port = rename(&published.port);
                }
                renamed.ready = ready(&container.ready);
                renamed.depends_on = apps(&container.depends_on)?;
                // phase names a volume `<workspace>.<volume>` for every app
                // of the workspace, so a volume keeps its file's prefix
                // to stay apart from another checkout's volume.
                renamed.volumes = container
                    .volumes
                    .iter()
                    .map(|(volume, mount)| (rename(volume), mount.clone()))
                    .collect();
                Ok((name, renamed))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            ports: names(&self.ports),
            routes: names(&self.routes),
            processes,
            containers,
            declared_by: self
                .declared_by
                .iter()
                .map(|(name, holder)| Ok((app(name)?, holder.clone())))
                .collect::<Result<_, _>>()?,
            ..self.clone()
        })
    }
}

impl Joined {
    /// Adds the names of `manifest`, the `mxv.toml` of a checkout whose
    /// prefix is `prefix`, as [`Joined::add`] adds them, with the names
    /// that they have in the merged manifest.
    pub fn add_prefixed(&mut self, manifest: &Manifest, prefix: &str) {
        let merged = |name: &str| crate::lookup::prefixed(prefix, name);
        self.add_merged(&manifest.services_renamed(&merged), &merged);
    }

    /// Adds the ports and units of `manifest`, with the names that
    /// `merged` gives them, and its services. A name is text here, because
    /// a merged name may be too long to run.
    pub(crate) fn add_merged(&mut self, manifest: &Manifest, merged: &dyn Fn(&str) -> String) {
        let services = manifest.services.iter();
        self.services
            .extend(services.map(|(name, service)| (name.clone(), service.clone())));
        self.ports
            .extend(manifest.ports.iter().map(|port| merged(port)));
        self.units.extend(
            manifest
                .processes
                .keys()
                .chain(manifest.containers.keys())
                .map(|unit| merged(unit.as_str())),
        );
        self.listened.extend(
            manifest
                .listeners()
                .into_iter()
                .map(|(port, unit)| (merged(&port), merged(&unit))),
        );
    }
}
