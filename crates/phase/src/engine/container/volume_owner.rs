//! The volume-owner step, which gives the root directory of each workspace
//! volume that a container app mounts to the user that the app runs as,
//! after the app's container is created and before it starts. Docker
//! creates a named volume owned by root, and copies the owner of the image
//! directory at the mount path onto an empty volume when `docker create`
//! runs, so a process that runs as another user could not write it.
//!
//! The owner comes from the same rule as the owner of the secret files,
//! [`secrets::chosen_owner`]: the app's `owner`, or else its run-as user,
//! or else the image's `USER`. `owner = "keep"` leaves every volume as it
//! is. A plan's `owner` of `0:0` gives the volumes to root, but a run-as
//! user or an image `USER` that is root leaves them as they are. A user
//! that is a name, such as `postgres`, is resolved to numbers by running
//! `id -u` and `id -g` in the app's image as that user, because the
//! helper that sets the owner runs busybox, whose `/etc/passwd` is not
//! the image's. A name that resolves to uid 0 is refused: only a plan's
//! numeric `owner` can name root.
//!
//! The image's author controls the text of its `USER`, which may hold a
//! newline or a terminal escape sequence, so no error repeats it. An error
//! about a user from the image names the image's `USER` as its source, and
//! an error about the plan's run-as user prints it quoted. Docker's own
//! line can quote the user too, when `docker start` cannot find it in the
//! image's `/etc/passwd`, so a refused creation or start of the `id`
//! helper keeps none of Docker's text when the user came from the image.
//!
//! Each helper is a container that phase creates, starts, waits for and
//! removes: `docker create`, `docker start`, `docker wait` and `docker
//! rm`. Each of those prints only Docker's own text, so a failure carries
//! Docker's line as the other container commands do, apart from the `id`
//! helper's creation and start for a user from the image, as above. phase
//! never reads
//! what a helper writes, apart from the standard output of `id`, which
//! counts only when it is one number, and which no error repeats. A
//! helper runs with no network, every capability dropped (the chown
//! helper keeps only `CHOWN`), `no-new-privileges` and a read-only root
//! filesystem, and the chown helper mounts only its volume, at `/volume`.
//! It changes the owner of the volume's root directory alone, never
//! recursively.
//!
//! Every helper carries the workspace's labels, its app's label and
//! `mxv.role=volume-owner`, and the chown helper also names its volume
//! with `mxv.volume`. A run of phase that ends between a helper's
//! creation and its removal leaves the helper behind. [`remove_helpers`]
//! finds such helpers by their labels and removes them: `up` does so
//! before it sets any owner. `down`, a sweep and the removal of a
//! workspace's volumes remove them too, so a leftover helper never keeps a
//! volume in use.

use std::time::Instant;

use crate::cancel::Cancel;
use crate::engine::container::ContainerError;
use crate::engine::container::names::Scope;
use crate::engine::container::secrets::{self, run_as};
use crate::error::{PhaseError, VolumeOwnerProblem};
use crate::name::AppName;
use crate::plan::AppPlan;
use crate::plan::container::KEEP_OWNER;
use crate::record::DockerCause;
use crate::record::run::{UNCHANGED_ID, VolumeOwner};

mod helper;
#[cfg(test)]
mod tests;

pub(crate) use self::helper::{HELPER_IMAGE, remove_helpers, remove_helpers_with, set_owner};
use self::helper::{id_args, run_helper};

/// The owner that the volume-owner step wants for an app's volumes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// The step leaves the volumes as they are: the plan says `keep`, or
    /// the app runs as root and the plan names no owner.
    Skip,
    /// The step gives each volume to this numeric owner.
    Owner(VolumeOwner),
    /// The app runs as this user, which names a user or group, so the step
    /// resolves it to numbers in the app's image first.
    Resolve(RunAs),
}

/// A user that the app's containers run as and that names a user or group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunAs {
    /// The user, in Docker's `USER[:GROUP]` form.
    pub(crate) user: String,
    /// Whether the user is the image's `USER`, whose text no error repeats.
    pub(crate) from_image: bool,
}

impl RunAs {
    /// Returns the error that says `problem` stopped phase resolving this
    /// user for `app`. It holds the user's text only when the plan named
    /// the user.
    pub(crate) fn error(self, app: AppName, problem: VolumeOwnerProblem) -> PhaseError {
        PhaseError::VolumeOwner {
            app,
            user: (!self.from_image).then_some(self.user),
            problem,
        }
    }
}

/// Reports whether the owner of `app`'s volumes depends on its image's
/// `USER`: the plan names neither an owner nor a run-as user.
pub(crate) const fn needs_image_user(app: &AppPlan) -> bool {
    app.container.owner.is_none() && app.container.user.is_none()
}

/// Returns the owner that the volumes of `app` should have, when its image
/// runs as `image_user`, which is empty for root, as the module docs say.
pub(crate) fn wanted(app: &AppPlan, image_user: &str) -> Wanted {
    let explicit = app.container.owner.as_deref();
    if explicit == Some(KEEP_OWNER) {
        return Wanted::Skip;
    }
    let Some(text) = secrets::chosen_owner(explicit, run_as(app, image_user)) else {
        return Wanted::Skip;
    };
    match text.parse::<VolumeOwner>() {
        // Only the plan's own owner gives a volume to root. A run-as user
        // or an image `USER` of root means the app can write the volume
        // as Docker made it.
        Ok(owner) if owner.is_root() && explicit.is_none() => Wanted::Skip,
        Ok(owner) => Wanted::Owner(owner),
        Err(_) => Wanted::Resolve(RunAs {
            user: text,
            from_image: explicit.is_none() && app.container.user.is_none(),
        }),
    }
}

/// Returns the number that `id -u` or `id -g` printed as `printed`, or
/// `None` when it printed anything else than one decimal number on one
/// line, or [`UNCHANGED_ID`], which `chown` would read as no change.
pub(crate) fn parse_id(printed: &str) -> Option<u32> {
    let line = printed.strip_suffix('\n').unwrap_or(printed);
    if line.is_empty() || !line.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    line.parse().ok().filter(|id| *id != UNCHANGED_ID)
}

/// Returns Docker's line when `error` says that Docker refused to create
/// or start a helper.
fn refused_line(error: &ContainerError) -> Option<&str> {
    match error {
        ContainerError::Failed {
            operation: "volume owner create" | "volume owner start",
            cause: DockerCause::Refused,
            message,
            ..
        } => Some(message),
        ContainerError::Missing { .. }
        | ContainerError::ComposeMissing { .. }
        | ContainerError::NoAddressPool { .. }
        | ContainerError::Unavailable { .. }
        | ContainerError::Failed { .. }
        | ContainerError::Cancelled { .. }
        | ContainerError::Foreign { .. }
        | ContainerError::Unreadable { .. } => None,
    }
}

/// Resolves `user`, which names a user or group, to a numeric owner by
/// running `id -u` and `id -g` in `image` as that user, for an app of
/// `scope`. The outer result holds a Docker failure, and the inner one the
/// reason the user could not be an owner, which holds nothing that `id`
/// printed.
///
/// # Errors
///
/// Returns the errors of the docker commands.
pub(crate) fn resolve(
    scope: &Scope,
    image: &str,
    user: &RunAs,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<Result<VolumeOwner, VolumeOwnerProblem>, ContainerError> {
    let id = |flag: &str| -> Result<Result<u32, VolumeOwnerProblem>, ContainerError> {
        let ran = match run_helper(
            &id_args(scope, image, &user.user, flag),
            true,
            deadline,
            cancel,
        ) {
            Ok(ran) => ran,
            Err(error) => {
                let Some(line) = refused_line(&error) else {
                    return Err(error);
                };
                return Ok(Err(VolumeOwnerProblem::IdNotRun {
                    docker_line: (!user.from_image).then(|| line.to_owned()),
                }));
            }
        };
        if ran.status != 0 {
            return Ok(Err(VolumeOwnerProblem::IdFailed { status: ran.status }));
        }
        Ok(ran
            .stdout
            .as_deref()
            .and_then(parse_id)
            .ok_or(VolumeOwnerProblem::IdUnreadable))
    };
    let uid = match id("-u")? {
        Ok(0) => return Ok(Err(VolumeOwnerProblem::ResolvesToRoot)),
        Ok(uid) => uid,
        Err(problem) => return Ok(Err(problem)),
    };
    Ok(id("-g")?.map(|gid| VolumeOwner {
        uid,
        gid: Some(gid),
    }))
}
