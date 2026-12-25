//! Checks the `[containers.<name>]` tables.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use phase::AppName;
use toml::Spanned;

use super::process::{check_variable, ready_timeout};
use super::raw::{RawContainer, RawManifest};
use super::routes::{Hosted, check_hosts};
use super::{
    Container, DEFAULT_READY_TIMEOUT, Errors, ManifestError, Published, Ready, ReadyCheck,
    other_units,
};
use crate::name::{is_unit_name, quoted, quoted_path};
use crate::redacted::Redacted;

/// The most bytes of an image reference.
const MOST_IMAGE_BYTES: usize = 255;

/// What the checks of a manifest's containers share.
pub(super) struct Shared<'a> {
    /// The ports that the manifest and the manifests it joins declare.
    pub(super) known: &'a [String],
    /// The names of the manifest's units and of the units it joins.
    pub(super) names: &'a BTreeSet<&'a str>,
    /// The routes of the manifest.
    pub(super) routes: &'a [String],
}

/// Returns the checked containers of `raw`, recording each port a container
/// publishes in `listeners` and each host name it lists in `hosted`.
pub(super) fn check_containers(
    errors: &Errors<'_>,
    raw: &RawManifest,
    shared: &Shared<'_>,
    listeners: &mut BTreeMap<String, String>,
    hosted: &mut BTreeSet<String>,
) -> Result<BTreeMap<AppName, Container>, ManifestError> {
    let mut containers = BTreeMap::new();
    for (name, raw_container) in &raw.containers {
        let mut container =
            check_container(errors, name, raw_container, shared.known, shared.names)?;
        container.hosts = check_hosts(
            errors,
            &Hosted {
                kind: "container",
                unit: name.get_ref(),
                ports: container
                    .ports
                    .iter()
                    .map(|published| published.port.as_str())
                    .collect(),
                routes: shared.routes,
            },
            &raw_container.hosts,
            hosted,
        )?;
        for (published, key) in container.ports.iter().zip(raw_container.ports.values()) {
            if let Some(other) = listeners.get(&published.port) {
                return Err(errors.invalid(
                        &key.span(),
                        format!(
                            "{other_q} and {} both listen on the port {}, which has at most one listener",
                            quoted(name.get_ref()),
                            quoted(&published.port), other_q = quoted(other)
                        ),
                    ));
            }
            listeners.insert(published.port.clone(), name.get_ref().clone());
        }
        containers.extend(other_units::app(name.get_ref()).map(|app| (app, container)));
    }
    Ok(containers)
}

/// Reports whether `image` is pinned: it carries a digest, or a tag other
/// than `latest`. A tag follows the last `:` after the last `/`, because a
/// registry's host may carry a port, as in `localhost:5000/busybox`.
fn is_pinned(image: &str) -> bool {
    if image.contains('@') {
        return true;
    }
    let last = image.rsplit('/').next().unwrap_or(image);
    last.rsplit_once(':')
        .is_some_and(|(_, tag)| !tag.is_empty() && tag != "latest")
}

/// Reports whether `image` holds only the characters of an image
/// reference and does not start with `-`, so docker never reads it as an
/// option.
fn is_image(image: &str) -> bool {
    image.len() <= MOST_IMAGE_BYTES
        && image
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && image
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-/:@".contains(character))
}

/// Returns the `owner` key of the container `container`, which phase must
/// accept and which needs a volume to apply to.
fn container_owner(
    errors: &Errors<'_>,
    container: &str,
    owner: Option<&Spanned<String>>,
    volumes: &BTreeMap<String, String>,
) -> Result<Option<String>, ManifestError> {
    let Some(owner) = owner else {
        return Ok(None);
    };
    if volumes.is_empty() {
        return Err(errors.invalid(
            &owner.span(),
            format!(
                "the container {container_q} sets `owner` and mounts no volume, and `owner` sets only the owner of a container's volumes",
            container_q = quoted(container)
            ),
        ));
    }
    if !phase::is_volume_owner(owner.get_ref()) {
        return Err(errors.invalid(
            &owner.span(),
            format!(
                "the owner {} of {container_q} is not `keep` or a numeric uid or uid:gid such as 999:999, whose ids are below 4294967295",
                quoted(owner.get_ref()), container_q = quoted(container)
            ),
        ));
    }
    Ok(Some(owner.get_ref().clone()))
}

/// Checks the image `raw` of the container `container`: an image reference
/// that is pinned and that phase can run. Returns the image.
fn check_image(
    errors: &Errors<'_>,
    container: &str,
    raw: &Spanned<String>,
) -> Result<String, ManifestError> {
    let image = raw.get_ref();
    if !is_image(image) {
        return Err(errors.invalid(
            &raw.span(),
            format!(
                "the image {image_q} of {container_q} is not an image reference",
                image_q = quoted(image),
                container_q = quoted(container)
            ),
        ));
    }
    // phase refuses some images that pass both checks, such as one with a
    // user name and a password before an '@'. Its refusal quotes the
    // image, so the manifest refuses such an image itself, in words that
    // quote it only when it is quotable.
    if !is_pinned(image) || phase::ImageReference::try_from(image.clone()).is_err() {
        return Err(errors.invalid(
            &raw.span(),
            format!(
                "the image {image_q} of {container_q} is not pinned; pin it with a tag other than `latest`, or with a digest",
            image_q = quoted(image), container_q = quoted(container)
            ),
        ));
    }
    Ok(image.clone())
}

/// Checks one raw container against the declared `ports` and the `names`
/// of processes and containers, and returns it.
fn check_container(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    raw: &RawContainer,
    ports: &[String],
    names: &BTreeSet<&str>,
) -> Result<Container, ManifestError> {
    let container = name.get_ref();
    if !is_unit_name(container) {
        return Err(errors.invalid(
            &name.span(),
            format!("{container_q} is not a container name, which holds 1 to 64 letters, digits, '-' and '_'", container_q = quoted(container)),
        ));
    }
    let image = check_image(errors, container, &raw.image)?;
    let mut env = BTreeMap::new();
    for (variable, value) in &raw.env {
        check_variable(errors, container, variable)?;
        env.insert(variable.get_ref().clone(), Redacted::new(value.clone()));
    }
    let mut published = Vec::new();
    for (key, port) in &raw.ports {
        let number = key
            .get_ref()
            .parse::<u16>()
            .ok()
            .filter(|number| *number > 0)
            .ok_or_else(|| {
                errors.invalid(
                    &key.span(),
                    format!(
                        "{} of {container_q} is not a container port, which is a number from 1 to 65535",
                        quoted(key.get_ref()), container_q = quoted(container)
                    ),
                )
            })?;
        if !ports.contains(port.get_ref()) {
            return Err(errors.invalid(
                &port.span(),
                format!(
                    "the container {container_q} publishes the port {}, which `ports` does not declare",
                    quoted(port.get_ref()), container_q = quoted(container)
                ),
            ));
        }
        published.push(Published {
            container: number,
            port: port.get_ref().clone(),
        });
    }
    published.sort_by_key(|published| published.container);
    let mut volumes = BTreeMap::new();
    for (volume, path) in &raw.volumes {
        if !is_unit_name(volume.get_ref()) {
            return Err(errors.invalid(
                &volume.span(),
                format!(
                    "{} of {container_q} is not a volume name, which holds 1 to 64 letters, digits, '-' and '_'",
                    quoted(volume.get_ref()), container_q = quoted(container)
                ),
            ));
        }
        let mount = path.get_ref();
        if !mount.starts_with('/') || mount.contains([':', ',']) {
            return Err(errors.invalid(
                &path.span(),
                format!(
                    "the volume {} of {container_q} mounts at {mount_q}, which is not an absolute path without ':' or ','",
                    quoted(volume.get_ref()), container_q = quoted(container), mount_q = quoted_path(Path::new(mount))
                ),
            ));
        }
        volumes.insert(volume.get_ref().clone(), mount.clone());
    }
    let owner = container_owner(errors, container, raw.owner.as_ref(), &volumes)?;
    let only = match published.as_slice() {
        [one] => Some(one.port.clone()),
        _ => None,
    };
    let ready = match &raw.ready {
        Some(ready) => {
            let timeout = ready_timeout(errors, container, ready)?;
            if let Some(log) = &ready.log {
                return Err(errors.invalid(
                    &log.span(),
                    format!(
                        "the `ready` table of {container_q} sets `log`, and a container's readiness check waits only for a port",
                    container_q = quoted(container)
                    ),
                ));
            }
            let port = match &ready.port {
                Some(port) => {
                    if !published.iter().any(|published| &published.port == port.get_ref()) {
                        return Err(errors.invalid(
                            &port.span(),
                            format!(
                                "the readiness port {} of {container_q} is not a port it publishes",
                                quoted(port.get_ref()), container_q = quoted(container)
                            ),
                        ));
                    }
                    port.get_ref().clone()
                }
                None => only.clone().ok_or_else(|| {
                    errors.invalid(
                        &raw.image.span(),
                        format!(
                            "the `ready` table of {container_q} names no port, and the container does not publish exactly one port to default to",
                        container_q = quoted(container)
                        ),
                    )
                })?,
            };
            Some(Ready {
                check: ReadyCheck::Port(port),
                timeout,
            })
        }
        None => only.map(|port| Ready {
            check: ReadyCheck::Port(port),
            timeout: DEFAULT_READY_TIMEOUT,
        }),
    };
    if let Some(permissions) = &raw.permissions {
        return Err(errors.invalid(
            &permissions.span(),
            format!(
                "the container {container_q} has permissions, which only a host process takes, because phase's sandbox holds host processes and Docker runs a container",
            container_q = quoted(container)
            ),
        ));
    }
    let dependencies = other_units::check_dependencies(errors, container, &raw.depends_on, names)?;
    Ok(Container {
        image: image.clone(),
        command: raw.command.clone(),
        env,
        ports: published,
        volumes,
        owner,
        ready,
        depends_on: other_units::apps(&dependencies.own),
        other_units: dependencies.other,
        hosts: Vec::new(),
    })
}
