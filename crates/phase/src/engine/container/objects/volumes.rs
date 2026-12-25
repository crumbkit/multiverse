//! The docker commands on one volume whose labels are phase's: its
//! inspection, which alone makes the handle [`OwnedVolume`], its creation and
//! its deletion. The `volumes` module of the container engine decides which
//! volumes of a workspace a removal deletes, and calls these.

use crate::engine::container::ContainerError as Error;
use crate::engine::container::command::quick;
use crate::engine::container::names::{Label, Scope, VolumeKey, VolumeName};
use crate::engine::container::objects::labels_format;

/// A named volume of the scope whose labels name the scope and the
/// volume, as an inspection found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnedVolume {
    /// The volume's name.
    name: VolumeName,
}

impl OwnedVolume {
    /// Returns the volume's name.
    pub(crate) const fn name(&self) -> &VolumeName {
        &self.name
    }
}

/// Runs `docker volume inspect` of `name` with `format`, and returns what
/// it printed, or `None` when the volume does not exist.
fn inspect_volume_with(name: &VolumeName, format: &str) -> Result<Option<String>, Error> {
    let finished = quick(
        ["volume", "inspect", "--format", format, "--", name.as_str()],
        "volume inspect",
    )?;
    if finished.missing() {
        return Ok(None);
    }
    finished.checked("volume inspect", None).map(Some)
}

/// Returns the named volume `name` of `scope` that `docker volume inspect`
/// printed as `printed`, with the labels' format of a volume.
///
/// # Errors
///
/// Returns [`Error::Foreign`] when `name` is not a name of the scope,
/// or its labels do not name the scope and the volume.
pub(in crate::engine::container) fn mint_volume(
    scope: &Scope,
    name: &VolumeName,
    printed: &str,
) -> Result<OwnedVolume, Error> {
    let owned = name
        .as_str()
        .strip_prefix(&scope.volume_prefix())
        .is_some_and(|volume| scope.owns(printed.trim_end_matches('\n'), Label::Volume, volume));
    if owned {
        Ok(OwnedVolume { name: name.clone() })
    } else {
        Err(Error::Foreign {
            kind: "volume",
            name: name.as_str().to_owned(),
        })
    }
}

/// Inspects the named volume `name` and returns it as a volume of `scope`,
/// or `None` when it does not exist.
///
/// # Errors
///
/// Returns [`Error::Foreign`] as [`mint_volume`] describes, and the
/// errors of `docker version` and [`Error::Failed`].
pub(crate) fn inspect_volume(
    scope: &Scope,
    name: &VolumeName,
) -> Result<Option<OwnedVolume>, Error> {
    let format = labels_format(".Labels");
    inspect_volume_with(name, &format)?
        .map(|printed| mint_volume(scope, name, &printed))
        .transpose()
}

/// Inspects `volume` again, and returns it when it still exists and is the
/// scope's, or `None` when it does not exist.
///
/// # Errors
///
/// Returns the errors of [`inspect_volume`].
pub(crate) fn reinspect_volume(
    scope: &Scope,
    volume: &OwnedVolume,
) -> Result<Option<OwnedVolume>, Error> {
    inspect_volume(scope, &volume.name)
}

/// Returns the named volume `name` of `scope`, after creating it with the
/// scope's labels for the volume `key` when it does not exist. The volume
/// is inspected again after its creation, because `docker volume create`
/// succeeds for a volume that another program created meanwhile.
///
/// # Errors
///
/// Returns [`Error::Foreign`] when a volume with the name lacks the
/// scope's labels, and the errors of `docker version` and
/// [`Error::Failed`].
pub(crate) fn ensure_volume(scope: &Scope, key: &VolumeKey) -> Result<OwnedVolume, Error> {
    let name = scope.volume_name(key);
    if let Some(volume) = inspect_volume(scope, &name)? {
        return Ok(volume);
    }
    let mut args = vec!["volume".to_owned(), "create".to_owned()];
    args.extend(scope.labels(Label::Volume, key.as_str()).arguments());
    args.extend(["--".to_owned(), name.as_str().to_owned()]);
    quick(args, "volume create")?.checked("volume create", None)?;
    inspect_volume(scope, &name)?.ok_or_else(|| {
        Error::unexpected(
            "volume create",
            None,
            format!("docker created the volume {name} and no longer has it"),
        )
    })
}

/// Deletes `volume`. A volume that no longer exists counts as deleted.
///
/// # Errors
///
/// Returns the errors of `docker version` and
/// [`Error::Failed`].
pub(crate) fn delete_volume(volume: OwnedVolume) -> Result<(), Error> {
    let finished = quick(["volume", "rm", "--", volume.name.as_str()], "volume rm")?;
    if !finished.missing() {
        finished.checked("volume rm", None)?;
    }
    Ok(())
}
