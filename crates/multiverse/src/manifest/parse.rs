//! Turns the tables of a manifest into its type. The order of the checks
//! here decides which problem a person sees first.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use toml::Spanned;

use super::container::{Shared, check_containers};
use super::not_parsed::Stage;
use super::order::check_cycle;
use super::permissions::check_listen_grants;
use super::process::{Root, check_process};
use super::raw::{RawManifest, RawTask};
use super::routes::{Hosted, check_hosts, check_ports, check_routes};
use super::runnable::check_runnable;
use super::secret_source::check_secrets;
use super::top_level::{check_reserved_names, check_top_level, check_version_and_reserved};
use super::{
    Command, CommandKey, Errors, Joined, Manifest, ManifestError, Task, TaskName, deployed,
    other_units, services, task_name,
};
use crate::disposable::{BadGlob, PathGlob};
use crate::host::ManifestNames;
use crate::name::{quoted, quoted_path};
use crate::needs::{Declared, Holder};
use crate::service::Service;

/// Returns the `[needs.*]` and `[provides.*]` tables of the manifest
/// `text`, read from `path`, under [`Holder::Workspace`], and adds a
/// warning to `warnings` for each table that [`crate::needs::parse`]
/// refuses, with the file, line and code in front. A provide may name a
/// unit of `units`, the units of the file and of the manifests it joins.
fn needs_of(
    text: &str,
    path: &Path,
    units: &BTreeSet<&str>,
    warnings: &mut Vec<String>,
) -> BTreeMap<Holder, Declared> {
    let parsed = crate::needs::parse(text, &|unit| units.contains(unit));
    for refusal in &parsed.refusals {
        let place = refusal.line.map_or_else(
            || crate::printable::path_in_quotes(path),
            |line| format!("{}:{line}", crate::printable::path_in_quotes(path)),
        );
        warnings.push(format!(
            "{place}: {}: {}",
            refusal.code.as_str(),
            refusal.message
        ));
    }
    if parsed.declared.is_empty() {
        BTreeMap::new()
    } else {
        BTreeMap::from([(Holder::Workspace, parsed.declared)])
    }
}

/// Reports whether `path` is relative and never leaves the directory it
/// starts in.
pub(super) fn stays_inside(path: &Path) -> bool {
    let mut depth: usize = 0;
    for component in path.components() {
        match component {
            Component::Normal(_) => depth = depth.saturating_add(1),
            Component::CurDir => {}
            Component::ParentDir => match depth.checked_sub(1) {
                Some(less) => depth = less,
                None => return false,
            },
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

impl Manifest {
    /// Parses the manifest `text`, which was read from `path`.
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] that names the line of the first
    /// problem it finds.
    pub fn parse(text: &str, path: &Path) -> Result<Self, ManifestError> {
        Self::parse_joining(text, path, &Joined::default())
    }

    /// Parses the manifest `text`, read from `path`, as [`Manifest::parse`]
    /// does, for a manifest that joins other manifests whose names are
    /// `joined`: its units may refer to `joined`'s ports and depend on its
    /// units, as the workspace manifest of a workspace with several
    /// checkouts may refer to the prefixed names of its checkouts. The
    /// returned manifest declares only its own names.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Manifest::parse`].
    pub fn parse_joining(text: &str, path: &Path, joined: &Joined) -> Result<Self, ManifestError> {
        Self::parse_in(text, path, joined, None, &ManifestNames::MXV)
    }

    /// Parses the manifest `text` as [`Manifest::parse_joining`] does, and
    /// when `checkout` names the directory that its paths are relative to,
    /// checks that each process's starmap file is a regular file there.
    pub(super) fn parse_in(
        text: &str,
        path: &Path,
        joined: &Joined,
        checkout: Option<&Path>,
        names: &ManifestNames,
    ) -> Result<Self, ManifestError> {
        let errors = Errors { path, text, names };
        let mut warnings = check_top_level(&errors, text)?;
        let raw: RawManifest =
            toml::from_str(text).map_err(|error| errors.of_toml(Stage::Schema, &error))?;
        check_version_and_reserved(&errors, &raw)?;
        let ports = check_ports(&errors, &raw.ports)?;
        let routes = check_routes(&errors, &raw.routes, &ports, joined)?;
        check_reserved_names(&errors, &raw)?;
        let services = services::check_services(&errors, &raw.service)?;
        let names: BTreeSet<&str> = raw
            .processes
            .keys()
            .chain(raw.containers.keys())
            .map(|name| name.get_ref().as_str())
            .chain(joined.units.iter().map(String::as_str))
            .collect();
        let known: Vec<String> = ports
            .iter()
            .chain(joined.ports.iter().filter(|port| !ports.contains(port)))
            .cloned()
            .collect();
        if let Some(name) = raw.containers.keys().find(|name| {
            raw.processes
                .keys()
                .any(|process| process.get_ref() == name.get_ref())
        }) {
            return Err(errors.invalid(
                &name.span(),
                format!(
                    "{} is both a process and a container, and they share one set of names",
                    quoted(name.get_ref())
                ),
            ));
        }
        let mut processes = BTreeMap::new();
        let mut listeners: BTreeMap<String, String> = BTreeMap::new();
        let mut hosted: BTreeSet<String> = BTreeSet::new();
        for (name, raw_process) in &raw.processes {
            let mut process = check_process(
                &errors,
                name,
                raw_process,
                &known,
                &names,
                &Root {
                    checkouts: &joined.checkouts,
                    checkout,
                },
            )?;
            let own: Vec<&Spanned<String>> = raw_process
                .env
                .keys()
                .chain(raw_process.ports.keys())
                .collect();
            process.needs = services::check_needs(
                &errors,
                name.get_ref(),
                &raw_process.needs,
                &own,
                &services,
                &joined.services,
                true,
            )?;
            if let (Some(port), Some(listen)) = (&process.listen, &raw_process.listen) {
                if let Some(other) = listeners.get(port) {
                    return Err(errors.invalid(
                        &listen.span(),
                        format!(
                            "the processes {other_q} and {} both listen on the port {port_q}, which has at most one listener",
                            quoted(name.get_ref()), other_q = quoted(other), port_q = quoted(port)
                        ),
                    ));
                }
                listeners.insert(port.clone(), name.get_ref().clone());
            }
            process.hosts = check_hosts(
                &errors,
                &Hosted {
                    kind: "process",
                    unit: name.get_ref(),
                    ports: process.listen.iter().map(String::as_str).collect(),
                    routes: &routes,
                },
                &raw_process.hosts,
                &mut hosted,
            )?;
            processes.extend(other_units::app(name.get_ref()).map(|app| (app, process)));
        }
        let containers = check_containers(
            &errors,
            &raw,
            &Shared {
                known: &known,
                names: &names,
                routes: &routes,
            },
            &mut listeners,
            &mut hosted,
        )?;
        check_listen_grants(&errors, &raw, &listeners, joined)?;
        let mut tasks = BTreeMap::new();
        for (name, raw_task) in &raw.tasks {
            let (task_name, task) = check_task(&errors, name, raw_task, &services, joined)?;
            tasks.insert(task_name, task);
        }
        let (secrets, sources) = check_secrets(&errors, &raw.secrets)?;
        let deployed = deployed::check_deployed(&errors, &raw.deployed)?;
        let globs = |raw: &[Spanned<String>],
                     parse: fn(&str) -> Result<PathGlob, BadGlob>,
                     key: &str| {
            raw.iter()
                    .map(|glob| {
                        parse(glob.get_ref()).map_err(|reason| {
                            // Only the config file's own `disposable` list may
                            // name files or end in a wildcard, so only that
                            // key's message says where such a glob belongs.
                            let elsewhere = match (key, &reason) {
                                ("disposable", BadGlob::NotDirectory | BadGlob::Wildcard) => {
                                    "; only the config file's `disposable` may name files or use a wildcard in the last name"
                                }
                                _ => "",
                            };
                            errors.invalid(
                                &glob.span(),
                                format!(
                                    "the {key} glob {} is refused: {reason}{elsewhere}",
                                    quoted_path(Path::new(glob.get_ref()))
                                ),
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()
        };
        let manifest = Self {
            ports,
            routes,
            processes,
            containers,
            disposable: globs(&raw.disposable, PathGlob::parse_directory, "disposable")?,
            clone_on_new: globs(&raw.clone_on_new, PathGlob::parse_clone, "clone_on_new")?,
            services,
            tasks,
            secrets,
            secret_sources: sources,
            needs: needs_of(text, path, &names, &mut warnings),
            warnings,
            deployed,
            ..Self::default()
        };
        check_cycle(&errors, &raw)?;
        check_runnable(&errors, &raw, &manifest, joined)?;
        Ok(manifest)
    }
}

/// Checks the task `name` and returns its name and the task. Its `needs`
/// name services of `services` or of `joined`.
fn check_task(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    raw: &RawTask,
    services: &BTreeMap<String, Service>,
    joined: &Joined,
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
        &[],
        services,
        &joined.services,
        false,
    )?;
    Ok((
        task_name,
        Task {
            dir,
            argv,
            needs,
            gate: raw.gate.unwrap_or(true),
        },
    ))
}
