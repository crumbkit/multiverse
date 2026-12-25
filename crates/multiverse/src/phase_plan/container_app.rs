//! Plans the app of a container: its image, ports, volumes and readiness
//! probe, and the values of its variables.

use std::num::NonZeroU16;
use std::path::PathBuf;

use phase::{
    AppName, AppPlan, ImageReference, Probe, ProbeCheck, ProcessPlan, RunnerKind, Source,
    VolumeName,
};

use super::names::port_name;
use super::{Inputs, Unrunnable, UnrunnableKind, app_ports, main_process};
use crate::manifest::{Container, ReadyCheck};
use crate::printable::in_quotes;
use crate::redacted::Redacted;

/// Returns the plan of the container `container`, named `app`, and the
/// values of its variables.
pub(super) fn container_app(
    inputs: &Inputs<'_>,
    app: &AppName,
    container: &Container,
) -> Result<(AppPlan, Vec<(String, Redacted)>), Unrunnable> {
    let name = app.as_str();
    let image = ImageReference::try_from(container.image.clone()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "the image {} of `{name}` is not one phase runs, which is pinned by a tag other than `latest` or by an `@sha256:` digest: {error}", in_quotes(&container.image)
        ),
    })?;
    let mut plan = AppPlan::new(app.clone(), RunnerKind::Container, Source::image(image));
    plan.ports = app_ports(
        inputs,
        name,
        container
            .ports
            .iter()
            .map(|published| published.port.as_str()),
    )?;
    plan.depends.clone_from(&container.depends_on);
    plan.container.owner.clone_from(&container.owner);
    let mut main = ProcessPlan::new(
        main_process()?,
        container.command.clone().unwrap_or_default(),
    );
    main.env = container.env.keys().cloned().collect();
    for published in &container.ports {
        let inside = NonZeroU16::new(published.container).ok_or_else(|| Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!("`{name}` publishes the container port 0"),
        })?;
        main.publish
            .insert(port_name(name, &published.port)?, inside);
    }
    for (volume, mount) in &container.volumes {
        let volume = VolumeName::try_from(volume.clone()).map_err(|error| Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the volume {} of `{name}` is not a volume name phase accepts: {error}",
                in_quotes(volume)
            ),
        })?;
        main.volumes.insert(volume, PathBuf::from(mount));
    }
    if let Some(ready) = &container.ready {
        if let ReadyCheck::Port(port) = &ready.check {
            main.ready = Some(Probe::new(ProbeCheck::tcp(port_name(name, port)?)));
        }
        main.ready_timeout = ready.timeout;
    }
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    let vars = container
        .env
        .iter()
        .map(|(variable, value)| (variable.clone(), value.clone()))
        .collect();
    Ok((plan, vars))
}
