//! Gives the volumes that an app mounts to the user that its containers run
//! as, at the points of a start where that is safe, and keeps the record of
//! each volume's owner. The helper that changes one volume's owner is in the
//! container engine's `volume_owner` module, and the docker commands on a
//! volume are in `objects::volumes`.

use crate::engine::container::ContainerError;
use crate::engine::container::app;
use crate::engine::container::names::{Scope, VolumeKey};
use crate::engine::container::objects::{self, ensure_image, ensure_volume};
use crate::engine::container::runner::{ComposeRunner, Halt, docker_error, halt, left};
use crate::engine::container::secrets::ImageConfig;
use crate::engine::container::volume_owner;
use crate::engine::containers::{Before, ContainerStart, ContainersStarted};
use crate::error::PhaseError;
use crate::record::DockerName;
use crate::record::run::VolumeOwner;
use crate::source::Source;

/// Returns `checked` as the start goes on from it. A failure to check the
/// owner of a running process's volume, because Docker refused a step, a
/// helper failed or the app's image cannot be read, leaves the container
/// running, so it becomes a note in `started`. A cancelled start and a
/// failure to write the record still end the start.
pub(super) fn unchecked_owners(
    checked: Result<(), Halt>,
    started: &mut ContainersStarted,
) -> Result<(), Halt> {
    match checked {
        Err(Halt::Failed(error @ (PhaseError::Docker { .. } | PhaseError::VolumeOwner { .. }))) => {
            started.owners_unchecked = Some(error.to_string());
            Ok(())
        }
        other => other,
    }
}

/// Returns the volumes, with their record names, that the processes `up`
/// leaves running mount and that no process it starts mounts.
fn running_volumes(
    start: &ContainerStart<'_>,
    scope: &Scope,
) -> Result<Vec<(VolumeKey, DockerName)>, Halt> {
    let starting = app::process_volume_keys(start.app, &start.processes);
    app::process_volume_keys(start.app, &start.running)
        .into_iter()
        .filter(|key| !starting.contains(key))
        .map(|key| volume_docker_name(scope, &key).map(|name| (key, name)))
        .collect()
}

/// Returns the name of the volume `key` of `scope` as the run record
/// holds it.
fn volume_docker_name(scope: &Scope, key: &VolumeKey) -> Result<DockerName, Halt> {
    scope.volume_name(key).as_str().parse().map_err(|_| {
        Halt::Failed(docker_error(&ContainerError::unexpected(
            "volume create",
            None,
            format!("{} is not a Docker name", scope.volume_name(key)),
        )))
    })
}

/// Gives the root directory of the volume `key` to `owner` through a
/// helper. The caller has made sure Docker has the helper's image. The
/// record names no owner for the volume while the helper runs, so a run
/// that ends meanwhile claims none, and names `owner` once it has run.
pub(super) fn give_volume(
    start: &ContainerStart<'_>,
    scope: &Scope,
    key: &VolumeKey,
    owner: &VolumeOwner,
    before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
    started: &mut ContainersStarted,
) -> Result<(), Halt> {
    let name = volume_docker_name(scope, key)?;
    let recorded = |started: &mut ContainersStarted, owner: Option<VolumeOwner>| {
        if let Some((_, entry)) = started
            .volumes
            .iter_mut()
            .find(|(volume, _)| *volume == name)
        {
            *entry = owner;
        }
    };
    recorded(started, None);
    before(Before::VolumeOwner(&name))?;
    volume_owner::set_owner(scope, key, owner, start.deadline, start.cancel)
        .map_err(|error| halt(&error))?;
    recorded(started, Some(owner.clone()));
    Ok(())
}

impl ComposeRunner {
    /// Creates the workspace's volumes that `start.app` mounts into
    /// `started`, removes the app's leftover helpers, and returns the
    /// owner that the app wants for the volumes of the processes it
    /// starts, or `None` when they keep their owner. The owner is settled,
    /// and the helper's image pulled, before any volume is created and any
    /// container removed, so a user that cannot be resolved or a pull that
    /// fails leaves everything as it was.
    pub(super) fn ensure_volumes(
        &self,
        start: &ContainerStart<'_>,
        scope: &Scope,
        image_config: Option<&ImageConfig>,
        started: &mut ContainersStarted,
    ) -> Result<Option<VolumeOwner>, Halt> {
        let app = start.app;
        let keys = app::volume_keys(app);
        volume_owner::remove_helpers(scope.identity(), Some(&app.name))
            .map_err(|error| halt(&error))?;
        if keys.is_empty() {
            return Ok(None);
        }
        // The plan's owner needs no reading when only running processes
        // mount volumes and the record names each of them.
        let needs_plan = !start.processes.is_empty()
            || running_volumes(start, scope)?
                .iter()
                .any(|(_, name)| !start.owners.contains_key(name));
        let wanted = if needs_plan {
            self.volume_owner(start, scope, image_config)?
        } else {
            None
        };
        if wanted.is_some() && !app::process_volume_keys(app, &start.processes).is_empty() {
            ensure_image(&self.helper_image, left(start.build), start.cancel)
                .map_err(|error| halt(&error))?;
        }
        for key in keys {
            ensure_volume(scope, &key).map_err(|error| halt(&error))?;
            let name = volume_docker_name(scope, &key)?;
            // A volume that this start gives no owner keeps its record,
            // unless the app now leaves its volumes alone.
            let kept = if needs_plan && wanted.is_none() {
                None
            } else {
                start.owners.get(&name).cloned()
            };
            started.volumes.push((name, kept));
        }
        Ok(wanted)
    }

    /// Checks the owner of each volume that only processes `up` leaves
    /// running mount. A running process keeps the owner its container
    /// started with, so such a volume gets the recorded owner, and the
    /// `wanted` owner from the plan only when the record names none. No
    /// creation of a container follows, so Docker copies nothing onto
    /// such a volume.
    pub(super) fn check_running_volumes(
        &self,
        start: &ContainerStart<'_>,
        scope: &Scope,
        wanted: Option<&VolumeOwner>,
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
        started: &mut ContainersStarted,
    ) -> Result<(), Halt> {
        let mut pulled = false;
        for (key, name) in running_volumes(start, scope)? {
            let Some(owner) = start.owners.get(&name).or(wanted) else {
                continue;
            };
            if !pulled {
                ensure_image(&self.helper_image, left(start.build), start.cancel)
                    .map_err(|error| halt(&error))?;
                pulled = true;
            }
            give_volume(start, scope, &key, owner, before, started)?;
        }
        Ok(())
    }

    /// Returns the owner that the volumes of `start.app` should have, or
    /// `None` when they keep their owner, resolving a user's name in the
    /// app's image as [`volume_owner::resolve`] does.
    fn volume_owner(
        &self,
        start: &ContainerStart<'_>,
        scope: &Scope,
        image_config: Option<&ImageConfig>,
    ) -> Result<Option<VolumeOwner>, Halt> {
        let app = start.app;
        let Source::Image { image } = &app.source else {
            return Ok(None);
        };
        let fetched;
        let image_user = match image_config {
            Some(config) => config.user(),
            None if volume_owner::needs_image_user(app) => {
                fetched = objects::image_config(image.as_str()).map_err(|error| halt(&error))?;
                fetched.user()
            }
            None => "",
        };
        let run_as = match volume_owner::wanted(app, image_user) {
            volume_owner::Wanted::Skip => return Ok(None),
            volume_owner::Wanted::Owner(owner) => return Ok(Some(owner)),
            volume_owner::Wanted::Resolve(run_as) => run_as,
        };
        let resolved =
            volume_owner::resolve(scope, image.as_str(), &run_as, start.deadline, start.cancel)
                .map_err(|error| halt(&error))?;
        resolved
            .map(Some)
            .map_err(|problem| Halt::Failed(run_as.error(app.name.clone(), problem)))
    }
}
