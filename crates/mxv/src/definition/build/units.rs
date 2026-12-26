//! Builds the entry of one unit in the definition of a checkout.

use multiverse::unit_variables::UnitVariables;
use multiverse::{Container, DEFAULT_READY_TIMEOUT, Manifest, Process, ReadyCheck};

use super::super::document::{
    CommandForm, CommandUnit, ImageForm, ImageUnit, Ready, Starmap, UnitEntry, Variable,
};
use super::super::sorted;

/// Returns the entry of the unit `name` of `manifest`, or `None` when
/// the manifest declares no such unit.
pub(super) fn unit_entry(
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
            argv: process.argv.words().to_vec(),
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
