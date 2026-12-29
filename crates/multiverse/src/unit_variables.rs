//! The variables of each unit of a manifest, by name, each with whether
//! it is a secret, whether the unit needs it and what feeds its value, and
//! the starmap file that declares a process's variables.
//!
//! A unit's variables come from four places: the variables of a process's
//! starmap file, the process's `ports` and `env`, the `env` of each
//! service that the process lists in `needs`, and a container's `env`.
//! What feeds a variable is a [`FedBy`]: a port of the manifest, an output
//! of a need or a service, a constant that the manifest writes, or the
//! environment that the unit starts in. A variable that several places
//! name has each of their feeds.
//!
//! The variables that mxv adds for a local stand-in of a service, such as
//! the AWS SDKs' endpoint and credential variables and libpq's `PG`
//! variables, are left out, because a deployed service receives its own.
//! No value of a variable is read, so no value, secret reference or
//! password reaches what this module returns.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use starmap::{ProvidedRef, Source, Spec, Unset};

/// The starmap mode whose unset rule decides whether a unit needs a
/// variable.
pub use starmap::Mode;

use crate::canonical::sha256;
use crate::manifest::{Manifest, Process, StarmapFound, Unit};
use crate::paths::lexical;
use crate::phase_plan::Unrunnable;
use crate::phase_plan::provided::{
    NEED, PORT_KIND, URL_KIND, found_reason, not_parsed, starmap_file, starmap_invalid, unit_ports,
};

#[cfg(test)]
mod tests;

/// The qualifiers of a bind that name a unit, as the plan of `mxv up`
/// reads them.
const UNIT_QUALIFIERS: [&str; 2] = ["process", "app"];

/// The qualifier of a bind that names a port of a unit.
const PORT_QUALIFIER: &str = "port";

/// What feeds the value of a variable.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum FedBy {
    /// The host port of the named port of the manifest: `port:<name>`.
    Port(String),
    /// An output of a need or a service that the unit lists:
    /// `need:<need>.<output>`, such as `need:db.url` or
    /// `need:store.table.inbox`.
    Need {
        /// The need's or the service's name.
        need: String,
        /// The output, such as `url`, `port` or `table.inbox`.
        output: String,
    },
    /// A value that the manifest writes: `constant`.
    Constant,
    /// A value of the environment that the unit starts in, which the
    /// person or the deployer sets: `environment`.
    Environment,
}

impl fmt::Display for FedBy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Port(port) => write!(formatter, "port:{port}"),
            Self::Need { need, output } => write!(formatter, "need:{need}.{output}"),
            Self::Constant => formatter.write_str("constant"),
            Self::Environment => formatter.write_str("environment"),
        }
    }
}

/// One variable of a unit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnitVariable {
    /// The variable's name.
    pub name: String,
    /// Whether the starmap file declares it as a secret or a generated
    /// value.
    pub secret: bool,
    /// Whether the unit needs it: whether the starmap file requires it in
    /// the mode that [`unit_variables`] was given, or true for a variable
    /// that only the manifest names.
    pub required: bool,
    /// What feeds its value, at least one, in the order of their text.
    pub fed_by: Vec<FedBy>,
}

/// The starmap file of a process.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StarmapFile {
    /// The file, relative to the checkout.
    pub path: PathBuf,
    /// The SHA-256 digest of its bytes, as `sha256:` and lowercase hex.
    pub digest: String,
}

/// The variables of one unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnitVariables {
    /// The process's starmap file, or `None` for a container or a process
    /// that has none.
    pub starmap: Option<StarmapFile>,
    /// The variables, in name order.
    pub variables: Vec<UnitVariable>,
    /// The services that the process lists in `needs` and the needs that
    /// its starmap file's binds name, in name order.
    pub needs: Vec<String>,
    /// Each variable of the starmap file whose bind names a need, with
    /// that need, in the order of the variable's name.
    pub bound_needs: Vec<(String, String)>,
}

/// Returns the variables of each process and container of `manifest`, by
/// the unit's name. `checkout` is the directory that the manifest's paths
/// are relative to, and `mode` is the starmap mode whose unset rule decides
/// whether a unit needs a variable of its starmap file.
///
/// A process's starmap file is the one that its `starmap` key names, or
/// `<cwd>/starmap.toml` when the key is absent and that file exists, as
/// the plan of `mxv up` reads it.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`crate::UnrunnableKind::StarmapInvalid`] for
/// the first starmap file that cannot be read or does not parse, or that
/// is a default `<cwd>/starmap.toml` that is a symbolic link, is not a
/// regular file or reaches outside the checkout.
pub fn unit_variables(
    manifest: &Manifest,
    checkout: &Path,
    mode: Mode,
) -> Result<BTreeMap<String, UnitVariables>, Unrunnable> {
    let mut units = BTreeMap::new();
    for (name, process) in &manifest.processes {
        units.insert(
            name.to_string(),
            process_variables(manifest, checkout, name.as_str(), process, mode)?,
        );
    }
    for (name, container) in &manifest.containers {
        let mut found = Found::default();
        for variable in container.env.keys() {
            found.feed(variable, FedBy::Constant);
        }
        units.insert(
            name.to_string(),
            found.finish(None, BTreeSet::new(), BTreeMap::new()),
        );
    }
    Ok(units)
}

/// The variables of one unit as they are found, by name.
#[derive(Debug, Default)]
struct Found(BTreeMap<String, UnitVariable>);

impl Found {
    /// Returns the variable `name`, which needs a value and is no secret
    /// until a starmap file says otherwise.
    fn entry(&mut self, name: &str) -> &mut UnitVariable {
        self.0
            .entry(name.to_owned())
            .or_insert_with(|| UnitVariable {
                name: name.to_owned(),
                secret: false,
                required: true,
                fed_by: Vec::new(),
            })
    }

    /// Adds `fed_by` to what feeds the variable `name`.
    fn feed(&mut self, name: &str, fed_by: FedBy) {
        self.entry(name).fed_by.push(fed_by);
    }

    /// Returns the unit's variables, each fed by the environment when
    /// nothing else feeds it, with `starmap`, `needs` and `bound_needs`.
    fn finish(
        self,
        starmap: Option<StarmapFile>,
        needs: BTreeSet<String>,
        bound_needs: BTreeMap<String, String>,
    ) -> UnitVariables {
        let variables = self
            .0
            .into_values()
            .map(|mut variable| {
                if variable.fed_by.is_empty() {
                    variable.fed_by.push(FedBy::Environment);
                }
                variable.fed_by.sort_by_key(ToString::to_string);
                variable.fed_by.dedup();
                variable
            })
            .collect();
        UnitVariables {
            starmap,
            variables,
            needs: needs.into_iter().collect(),
            bound_needs: bound_needs.into_iter().collect(),
        }
    }
}

/// Returns the variables of the process `name` of `manifest`, each
/// required as its starmap file's unset rule says in `mode`.
fn process_variables(
    manifest: &Manifest,
    checkout: &Path,
    name: &str,
    process: &Process,
    mode: Mode,
) -> Result<UnitVariables, Unrunnable> {
    let mut found = Found::default();
    let mut needs: BTreeSet<String> = process.needs.iter().cloned().collect();
    let mut bound_needs = BTreeMap::new();
    let starmap = match read_starmap(checkout, name, process)? {
        Some((file, spec)) => {
            for (variable_name, variable) in spec.variables() {
                let entry = found.entry(variable_name.as_str());
                entry.required = matches!(variable.unset().in_mode(mode), Unset::Required);
                let fed_by = match variable.source() {
                    Source::Secret { .. } | Source::Generated { .. } => {
                        entry.secret = true;
                        None
                    }
                    Source::Provided(reference) => provided(manifest, reference),
                    // A setting, an inherited value and a source that a
                    // newer starmap adds come from the environment.
                    Source::Setting { .. } | Source::Inherited | _ => None,
                };
                if let Some(FedBy::Need { need, .. }) = &fed_by {
                    needs.insert(need.clone());
                    bound_needs.insert(variable_name.as_str().to_owned(), need.clone());
                }
                entry.fed_by.extend(fed_by);
            }
            Some(file)
        }
        None => None,
    };
    for (variable, port) in &process.ports {
        found.feed(variable, FedBy::Port(port.clone()));
    }
    for (variable, value) in &process.env {
        let ports: Vec<FedBy> = value
            .ports()
            .map(|port| FedBy::Port(port.to_owned()))
            .collect();
        if ports.is_empty() {
            found.feed(variable, FedBy::Constant);
        }
        for port in ports {
            found.feed(variable, port);
        }
    }
    for service_name in &process.needs {
        let Some(service) = manifest.services.get(service_name) else {
            continue;
        };
        for (variable, value) in &service.env {
            let outputs: Vec<FedBy> = value
                .placeholders()
                .map(|placeholder| FedBy::Need {
                    need: service_name.clone(),
                    output: placeholder
                        .text()
                        .trim_start_matches('{')
                        .trim_end_matches('}')
                        .to_owned(),
                })
                .collect();
            if outputs.is_empty() {
                found.feed(variable, FedBy::Constant);
            }
            for output in outputs {
                found.feed(variable, output);
            }
        }
    }
    Ok(found.finish(starmap, needs, bound_needs))
}

/// Returns what feeds a provided variable whose bind is `reference`: the
/// need that it names, or the port of a unit of `manifest` that it names,
/// or `None` when it names neither, such as a unit of another checkout or a
/// port that the unit does not have, which the environment then feeds.
fn provided(manifest: &Manifest, reference: &ProvidedRef) -> Option<FedBy> {
    let output = match reference.kind().as_str() {
        PORT_KIND => "port",
        URL_KIND => "url",
        _ => return None,
    };
    if let Some(need) = reference.qualifier(NEED) {
        return Some(FedBy::Need {
            need: need.to_owned(),
            output: output.to_owned(),
        });
    }
    let unit = UNIT_QUALIFIERS
        .iter()
        .find_map(|qualifier| reference.qualifier(qualifier))?;
    // A unit that this manifest does not declare belongs to another
    // checkout or to the workspace's manifest, and a port that the unit
    // does not have is one `mxv up` refuses, so the environment feeds both.
    let unit = manifest.unit(unit)?;
    let port = match reference.qualifier(PORT_QUALIFIER) {
        Some(port) if unit_ports(unit).contains(port) => port.to_owned(),
        Some(_) => return None,
        None => match unit {
            Unit::Process(process) => process.listen.clone()?,
            Unit::Container(container) => match container.ports.as_slice() {
                [only] => only.port.clone(),
                _ => return None,
            },
        },
    };
    manifest.ports.contains(&port).then_some(FedBy::Port(port))
}

/// Returns the starmap file of the process `name` with its spec, or `None`
/// when the process names no file and has no default one.
pub(crate) fn read_starmap(
    checkout: &Path,
    name: &str,
    process: &Process,
) -> Result<Option<(StarmapFile, Spec)>, Unrunnable> {
    let (file, named) = starmap_file(checkout, process);
    // A process whose cwd is `.` would name its default file
    // `<checkout>/./starmap.toml`.
    let file = lexical(&file);
    if !named {
        match crate::manifest::starmap_file_found(&file, checkout) {
            Ok(()) => {}
            Err(StarmapFound::Missing) => return Ok(None),
            Err(other) => {
                return Err(starmap_invalid(&file, checkout, name, found_reason(other)));
            }
        }
    }
    let text = crate::store::read_to_string(&file).map_err(|error| {
        starmap_invalid(&file, checkout, name, &format!("cannot be read: {error}"))
    })?;
    let spec = Spec::parse(&text)
        .map_err(|error| starmap_invalid(&file, checkout, name, &not_parsed(&text, &error)))?;
    let path = file.strip_prefix(checkout).unwrap_or(&file).to_path_buf();
    Ok(Some((
        StarmapFile {
            path,
            digest: sha256(text.as_bytes()),
        },
        spec,
    )))
}
