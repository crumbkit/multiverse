//! Builds the definition of a checkout from what mxv read of its files.

use std::collections::BTreeSet;

use multiverse::quoted;
use multiverse::unit_variables::{FedBy, UnitVariables};
use multiverse::{
    AttributeType, Container, DEFAULT_READY_TIMEOUT, KeyAttribute, Manifest, Process, ReadyCheck,
    Service, ServiceKind,
};

use super::document::{
    CommandForm, CommandUnit, Definition, ImageForm, ImageUnit, IndexParam, KindUsed, Mode,
    NeedEntry, Params, Provide, Provider, QueueParam, Ready, RepoNeed, ServiceNeed, SocketKind,
    Starmap, TableParam, Task, UnitEntry, Variable,
};
use super::{DefinitionFailure, Read, sorted};
use crate::needs::{need_row, warning};

/// The version of each kind of service that is built into mxv.
const BUILT_IN_VERSION: &str = "1.0";

/// Returns `kind` as the definition names it, such as `mxv/postgres`.
pub(crate) fn kind_name(kind: ServiceKind) -> String {
    format!("mxv/{}", kind.as_str())
}

/// Returns `kind` with its major version, such as `mxv/postgres@1`.
pub(crate) fn kind_spelling(kind: ServiceKind) -> String {
    format!("{}@1", kind_name(kind))
}

/// Returns the definition of the service `origin` from `read`, with only
/// the units of `units` when it names any, whose variables `read` made
/// required as their starmap files say in `mode`. `repo` is the `--repo`
/// as given, which a failure's recovery repeats. The commit and whether
/// the checkout has changes are left for the caller.
pub(crate) fn build(
    origin: &str,
    read: &Read,
    units: &[String],
    mode: Mode,
    repo: Option<&str>,
) -> Result<Definition, DefinitionFailure> {
    let empty = Manifest::default();
    let manifest = read.manifest.as_ref().unwrap_or(&empty);
    let mut causes: Vec<(Option<usize>, String)> = read
        .refusals
        .iter()
        .map(|refusal| (refusal.line, warning(refusal).line_text()))
        .collect();
    let mut repo_needs = Vec::new();
    for need in &read.declared.needs {
        match need_row(need, &[]) {
            Ok(row) => repo_needs.push(NeedEntry::Repo(RepoNeed {
                name: row.name,
                kind: row.contract,
                provider: row.repo.map(|repo| Provider { repo }),
                from: row.from,
            })),
            Err(refused) => causes.push((refused.line, refused.line_text())),
        }
    }
    let tables = causes.len();
    causes.extend(
        undeclared_binds(manifest, read)
            .into_iter()
            .map(|cause| (None, cause)),
    );
    if !causes.is_empty() {
        let binds = causes.len() - tables;
        causes.sort();
        return Err(DefinitionFailure::Incomplete {
            causes: causes.into_iter().map(|(_, cause)| cause).collect(),
            tables,
            binds,
        });
    }
    let selection = (!units.is_empty()).then(|| sorted(units));
    if let Some(chosen) = &selection {
        if let Some(unknown) = units.iter().find(|unit| manifest.unit(unit).is_none()) {
            return Err(DefinitionFailure::UnknownUnit {
                unit: unknown.clone(),
                declared: read
                    .manifest
                    .as_ref()
                    .map(|_| read.units.keys().cloned().collect()),
                repo: repo.map(ToOwned::to_owned),
            });
        }
        debug_assert!(chosen.iter().all(|unit| read.units.contains_key(unit)));
    }
    let chosen = |unit: &String| selection.as_ref().is_none_or(|names| names.contains(unit));
    let unit_entries: Vec<UnitEntry> = read
        .units
        .iter()
        .filter(|(name, _)| chosen(name))
        .filter_map(|(name, variables)| unit_entry(origin, manifest, name, variables))
        .collect();
    let used: BTreeSet<&String> = read
        .units
        .iter()
        .filter(|(name, _)| chosen(name))
        .flat_map(|(_, variables)| &variables.needs)
        .collect();
    let mut needs: Vec<NeedEntry> = manifest
        .services
        .iter()
        .map(|(name, service)| NeedEntry::Service(service_need(name, service)))
        .chain(repo_needs)
        .filter(|need| selection.is_none() || used.iter().any(|used| used.as_str() == need.name()))
        .collect();
    needs.sort_by(|left, right| left.name().cmp(right.name()));
    let kinds: BTreeSet<String> = manifest
        .services
        .iter()
        .filter(|(name, _)| needs.iter().any(|need| need.name() == name.as_str()))
        .map(|(_, service)| kind_name(service.kind))
        .collect();
    let (tasks, checkout_needs) = if selection.is_some() {
        (Vec::new(), Vec::new())
    } else {
        tasks_of(manifest, &used)
    };
    let provides: Vec<Provide> = read
        .declared
        .provides
        .iter()
        .filter(|provide| chosen(&provide.unit))
        .map(|provide| Provide {
            name: provide.name.clone(),
            kind: SocketKind::Socket,
            unit: provide.unit.clone(),
            path: provide.path.display().to_string(),
            workspace_only: true,
        })
        .collect();
    let mut definition = Definition {
        service: origin.to_owned(),
        commit: None,
        dirty: false,
        selection,
        mode,
        kinds_used: kinds
            .into_iter()
            .map(|kind| KindUsed {
                kind,
                version: BUILT_IN_VERSION.to_owned(),
                digest: None,
            })
            .collect(),
        needs,
        provides,
        units: unit_entries,
        tasks,
        checkout_needs,
        warnings: Vec::new(),
        digest: String::new(),
    };
    definition.digest = super::digest(&definition);
    definition.warnings = read.warnings.clone();
    Ok(definition)
}

/// Returns a cause for each starmap bind of a unit of `read` that names a
/// need that mxv.toml declares neither under `[service.<name>]` nor under
/// `[needs.<name>]`, which `mxv up` refuses, in the order of the unit and
/// the variable.
fn undeclared_binds(manifest: &Manifest, read: &Read) -> Vec<String> {
    let declared = |need: &str| {
        manifest.services.contains_key(need)
            || read
                .declared
                .needs
                .iter()
                .any(|declared| declared.name == need)
    };
    let mut causes = Vec::new();
    for (unit, found) in &read.units {
        let file = found
            .starmap
            .as_ref()
            .map_or_else(String::new, |file| file.path.display().to_string());
        for variable in &found.variables {
            for fed_by in &variable.fed_by {
                if let FedBy::Need { need, .. } = fed_by
                    && !declared(need)
                {
                    causes.push(format!(
                        "{file}: the variable {} of the unit {} binds the need {}, and mxv.toml declares no need {}",
                        quoted(&variable.name),
                        quoted(unit),
                        quoted(need),
                        quoted(need)
                    ));
                }
            }
        }
    }
    causes
}

/// Returns the tasks of `manifest` and the needs that only tasks list,
/// which no unit of `used` lists.
fn tasks_of(manifest: &Manifest, used: &BTreeSet<&String>) -> (Vec<Task>, Vec<String>) {
    let tasks: Vec<Task> = manifest
        .tasks
        .iter()
        .map(|(name, task)| Task {
            name: name.to_string(),
            argv: task.argv.words().to_vec(),
            dir: task.dir.display().to_string(),
            needs: sorted(&task.needs),
        })
        .collect();
    let only: BTreeSet<String> = tasks
        .iter()
        .flat_map(|task| &task.needs)
        .filter(|need| !used.contains(need))
        .cloned()
        .collect();
    (tasks, only.into_iter().collect())
}

/// Returns the entry of the service `name`.
fn service_need(name: &str, service: &Service) -> ServiceNeed {
    let attribute = |key: &KeyAttribute| {
        let kind = match key.kind {
            AttributeType::S => "S",
            AttributeType::N => "N",
            AttributeType::B => "B",
        };
        format!("{}:{kind}", key.name)
    };
    ServiceNeed {
        name: name.to_owned(),
        kind: kind_spelling(service.kind),
        params: Params {
            tables: service
                .tables
                .iter()
                .map(|(table_name, table)| {
                    (
                        table_name.clone(),
                        TableParam {
                            hash: attribute(&table.hash),
                            range: table.range.as_ref().map(attribute),
                            ttl: table.ttl.clone(),
                            indexes: table
                                .indexes
                                .iter()
                                .map(|(index_name, index)| {
                                    (
                                        index_name.clone(),
                                        IndexParam {
                                            hash: attribute(&index.hash),
                                            range: index.range.as_ref().map(attribute),
                                        },
                                    )
                                })
                                .collect(),
                        },
                    )
                })
                .collect(),
            buckets: service.buckets.iter().cloned().collect(),
            queues: service
                .queues
                .iter()
                .map(|(queue_name, queue)| {
                    (
                        queue_name.clone(),
                        QueueParam {
                            visibility_timeout_seconds: queue.visibility_timeout_seconds,
                        },
                    )
                })
                .collect(),
            keys: service.keys.iter().cloned().collect(),
        },
    }
}

/// Returns the entry of the unit `name` of `manifest`, or `None` when
/// the manifest declares no such unit.
fn unit_entry(
    origin: &str,
    manifest: &Manifest,
    name: &str,
    found: &UnitVariables,
) -> Option<UnitEntry> {
    let address = format!("{origin}#{name}");
    let variables: Vec<Variable> = found
        .variables
        .iter()
        .map(|variable| Variable {
            name: variable.name.clone(),
            secret: variable.secret,
            required: variable.required,
            fed_by: variable.fed_by.iter().map(ToString::to_string).collect(),
        })
        .collect();
    let starmap = found.starmap.as_ref().map(|file| Starmap {
        path: file.path.display().to_string(),
        digest: file.digest.clone(),
    });
    let routes = |ports: &[String]| -> Vec<String> {
        sorted(
            &manifest
                .routes
                .iter()
                .filter(|route| ports.contains(route))
                .cloned()
                .collect::<Vec<_>>(),
        )
    };
    if let Some(process) = manifest.processes.get(name) {
        let ports = process_ports(process);
        return Some(UnitEntry::Command(CommandUnit {
            address,
            form: CommandForm::Command,
            argv: process.argv.clone(),
            build: process.build.as_ref().map(|build| build.words().to_vec()),
            cwd: process.cwd.display().to_string(),
            routes: routes(&ports),
            ready: ready(process.ready.as_ref(), process.listen.clone()),
            ports,
            listen: process.listen.clone(),
            depends_on: sorted(&process.depends_on),
            needs: found.needs.clone(),
            starmap,
            variables,
        }));
    }
    let container = manifest.containers.get(name)?;
    let ports = container_ports(container);
    let only = match container.ports.as_slice() {
        [only] => Some(only.port.clone()),
        _ => None,
    };
    Some(UnitEntry::Image(ImageUnit {
        address,
        form: ImageForm::Image,
        image: container.image.clone(),
        command: container.command.clone(),
        volumes: container.volumes.clone(),
        owner: container.owner.clone(),
        publishes: container
            .ports
            .iter()
            .map(|published| super::document::Publish {
                container: published.container,
                port: published.port.clone(),
            })
            .collect(),
        routes: routes(&ports),
        ready: ready(container.ready.as_ref(), only),
        ports,
        depends_on: sorted(&container.depends_on),
        needs: found.needs.clone(),
        starmap,
        variables,
    }))
}

/// Returns the ports that `process` receives or listens on.
fn process_ports(process: &Process) -> Vec<String> {
    let ports: Vec<String> = process
        .ports
        .values()
        .chain(&process.listen)
        .cloned()
        .collect();
    sorted(&ports)
}

/// Returns the ports that `container` publishes.
fn container_ports(container: &Container) -> Vec<String> {
    let ports: Vec<String> = container
        .ports
        .iter()
        .map(|published| published.port.clone())
        .collect();
    sorted(&ports)
}

/// Returns the readiness check that mxv runs for a unit whose `ready`
/// table gives `declared`: that one, or else a connection to `port`, the
/// port that a unit without a table is ready on, or `None` when it has
/// neither.
fn ready(declared: Option<&multiverse::Ready>, port: Option<String>) -> Option<Ready> {
    match declared {
        Some(declared) => Some(match &declared.check {
            ReadyCheck::Port(port) => Ready {
                port: Some(port.clone()),
                log: None,
                timeout_seconds: seconds(declared.timeout),
            },
            ReadyCheck::Log(pattern) => Ready {
                port: None,
                log: Some(pattern.as_str().to_owned()),
                timeout_seconds: seconds(declared.timeout),
            },
            // A check that a newer multiverse adds has no field here yet.
            _ => return None,
        }),
        None => port.map(|port| Ready {
            port: Some(port),
            log: None,
            timeout_seconds: seconds(DEFAULT_READY_TIMEOUT),
        }),
    }
}

/// Returns `duration` in whole seconds. mxv.toml allows at most
/// [`multiverse::MOST_READY_SECONDS`], so the largest u32 is never reached.
fn seconds(duration: std::time::Duration) -> u32 {
    u32::try_from(duration.as_secs()).unwrap_or(u32::MAX)
}
