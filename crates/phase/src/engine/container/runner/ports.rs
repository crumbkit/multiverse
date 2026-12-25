//! Says which published port of a process docker or another program holds.

use std::net::{Ipv4Addr, SocketAddr, TcpListener};

use crate::engine::container::runner::{Halt, docker_error};
use crate::engine::container::{ContainerError, names};
use crate::plan::{AppPlan, ProcessPlan};

/// Returns the failure of a `docker compose up` of `service` that Docker
/// failed because a port is allocated, when the port is not one that the
/// process publishes, with Docker's own error line `docker_line`.
pub(super) fn unpublished_port(service: &names::ServiceName, docker_line: Option<String>) -> Halt {
    Halt::Failed(docker_error(
        &ContainerError::unexpected(
            "compose up",
            Some(service.as_str()),
            "docker reported a port that the process does not publish as allocated",
        )
        .with_docker_line(docker_line),
    ))
}

/// Returns the first of the published host ports of `process` that
/// something on 127.0.0.1 already holds, with its name.
pub(super) fn taken_port(app: &AppPlan, process: &ProcessPlan) -> Option<crate::name::PortName> {
    process.publish.keys().find_map(|port| {
        let host = app.ports.get(port)?.get();
        let free = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, host))).is_ok();
        (!free).then(|| port.clone())
    })
}

/// Returns the name of the published port of `process` whose host port is
/// `number`, or its first published port when docker named none.
pub(super) fn port_named(
    app: &AppPlan,
    process: &ProcessPlan,
    number: Option<u16>,
) -> Option<crate::name::PortName> {
    process
        .publish
        .keys()
        .find(|port| {
            number.is_some_and(|number| app.ports.get(*port).map(|host| host.get()) == Some(number))
        })
        .or_else(|| process.publish.keys().next())
        .cloned()
}
