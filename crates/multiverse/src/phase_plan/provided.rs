//! The provided variables of a host process's starmap file: each variable
//! whose source is `provided` and whose bind's kind is `multiverse/port` or
//! `multiverse/url`.
//!
//! A bind names a unit with `process` or `app`: a unit of the process's own
//! checkout by its bare name, such as `app = "web"`, and a unit of another
//! checkout of the workspace as `<checkout>/<unit>`, such as
//! `{ provided = "multiverse/url", app = "catalogue/api" }`, where the
//! checkout is its folder in the workspace. A bare name that the own
//! checkout does not declare names a unit of the workspace's own manifest.
//! `port` may name one of that unit's ports by the name its own manifest
//! gives it. Without `port` it names the port the unit listens on. The
//! names stay the same whatever the workspace's other checkouts, because
//! [`Place`] turns them into the merged manifest's prefixed names. [`PortProvider`] gives the host port
//! that the workspace holds for that port. [`UrlProvider`] gives the URL of
//! the proxy's route of that port, or `http://127.0.0.1:<port>` when the
//! proxy serves no route of it.
//!
//! A bind can name a need in place of a unit, with `need` alone, such as
//! `{ provided = "multiverse/url", need = "dispatcher-http" }`. The need
//! is a `[needs.<name>]` table of the manifest file that declares the
//! process, which [`crate::needs`] parsed. Its `repo` chooses the checkout
//! whose mirror's key below the mirror directory is the origin's key, or,
//! for a worktree checkout, which has no mirror, the checkout whose folder
//! is the origin's last name. That worktree case is the only one where a
//! folder satisfies a need bind. Its `from` names a
//! port of that checkout, or a unit whose listen port the bind names. A
//! required bind to a need whose repository has no checkout is refused
//! with the repository's origin, and an optional one is left unset. Every
//! origin that reaches a message, a field or a recovery is redacted, so a
//! password in a need's URL never reaches mxv's output.
//!
//! A bind to a provider that the workspace manifest marks as deployed,
//! with a `[deployed.<folder>]` table that [`crate::manifest::deployed`]
//! describes, is met without a checkout: a bind that names
//! `<folder>/<unit>`, where the workspace has no checkout `<folder>`, and
//! a need bind whose repository the workspace has no checkout of and that
//! the table's `repo`, or else its folder, matches. [`UrlProvider`] gives
//! the URL of the consumer's own entry, or else the table's `url`. A bind
//! that reaches a deployed table that gives no URL for it is refused, and
//! so is a [`PortProvider`] bind to one, because a deployed provider has no
//! local port.
//!
//! The process's starmap file is the one its `starmap` key names, or
//! `<cwd>/starmap.toml` when the key is absent and that file exists. A
//! process with neither has no provided variables.
//!
//! [`PortProvider`]: providers::PortProvider
//! [`UrlProvider`]: providers::UrlProvider

use std::path::{Path, PathBuf};

use starmap::{Name, ProvidedRef, Source, Spec};
use starmap_resolve::check_binds;

use super::{BindTarget, Inputs, RefusedBind, Unrunnable, UnrunnableKind, placed};
use crate::manifest::{Process, StarmapFound};
use crate::name::{quoted, quoted_path};

mod need;
mod place;
mod providers;
mod refusal;
mod skipped;
mod target;
#[cfg(test)]
mod tests;
mod texts;
mod unreachable;
mod values;

use place::Place;
pub(super) use place::{consumers, known};
use providers::{Neighbours, providers};
pub(super) use refusal::refusal;
use refusal::{Unknown, refused_bind};
pub(crate) use skipped::Skipped;
use skipped::skipped;
pub(crate) use target::unit_ports;
pub(crate) use texts::not_parsed;
pub(super) use unreachable::unreachable;
pub(super) use values::{Provided, values};

/// The kind of a bind whose value is a host port.
pub(crate) const PORT_KIND: &str = "multiverse/port";

/// The kind of a bind whose value is a URL.
pub(crate) const URL_KIND: &str = "multiverse/url";

/// The name of the starmap file that a process without a `starmap` key
/// reads in its `cwd`.
const DEFAULT_FILE: &str = "starmap.toml";

/// The qualifiers that a multiverse bind takes.
const QUALIFIERS: &[&str] = &["process", "app", "port", NEED];

/// The qualifier of a bind that names a need of the process's manifest
/// file in place of a unit and a port.
pub(crate) const NEED: &str = "need";

/// The value of `port` in the fields of a bind that names no port, which
/// asks for the port the unit listens on.
const LISTEN: &str = "listen";

/// Returns the starmap file of `process`, as an absolute path when the
/// plan's checkout is one, and whether its `starmap` key names it.
fn file_of(inputs: &Inputs<'_>, process: &Process) -> (PathBuf, bool) {
    starmap_file(inputs.checkout, process)
}

/// Returns the starmap file of `process`, below `checkout`, the directory
/// that its manifest's paths are relative to: the file that its `starmap`
/// key names, or else `<cwd>/starmap.toml`, and whether the key names it.
pub(crate) fn starmap_file(checkout: &Path, process: &Process) -> (PathBuf, bool) {
    match &process.starmap {
        Some(starmap) => (checkout.join(starmap), true),
        None => (checkout.join(&process.cwd).join(DEFAULT_FILE), false),
    }
}

/// Returns the spec of `process`, named `name`, and its file, or `None`
/// when the plan reads no starmap file or the process has none.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] when the
/// file cannot be read or does not parse.
pub(super) fn spec_of(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Option<(Spec, PathBuf)>, Unrunnable> {
    if !inputs.read_starmaps {
        return Ok(None);
    }
    let (file, named) = file_of(inputs, process);
    // A failure names the file relative to the process's checkout, whose
    // path has the form of the process's `cwd`, or else relative to the
    // directory that the manifest's paths start from, when the process
    // runs in none of the checkouts.
    let placed = placed(inputs, name, process);
    let root = placed
        .as_ref()
        .map_or(inputs.checkout, |(source, _)| source.as_path());
    if !named {
        // The default file gets the checks that the manifest gives a file
        // its `starmap` key names: a regular file inside the process's
        // checkout, and no symbolic link.
        let (source, _) = placed.as_ref().map_err(Clone::clone)?;
        match crate::manifest::starmap_file_found(&file, source) {
            Ok(()) => {}
            Err(StarmapFound::Missing) => return Ok(None),
            Err(found) => {
                return Err(starmap_invalid(&file, root, name, found_reason(found)));
            }
        }
    }
    let spec = read_spec(&file, root, name)?;
    Ok(Some((spec, file)))
}

/// Returns the spec of the starmap file `file` of the process `name`,
/// whose checkout is `root`.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] when the
/// file cannot be read or does not parse. A file that does not parse is
/// named by [`not_parsed`], so the message quotes no value of the file.
pub(crate) fn read_spec(file: &Path, root: &Path, name: &str) -> Result<Spec, Unrunnable> {
    let text = crate::store::read_to_string(file)
        .map_err(|error| starmap_invalid(file, root, name, &format!("cannot be read: {error}")))?;
    Spec::parse(&text)
        .map_err(|error| starmap_invalid(file, root, name, &not_parsed(&text, &error)))
}

/// Returns the failure of the starmap file `file` of the process `name`,
/// whose checkout is `root`, which `reason` says. The failure
/// names the file by its path relative to `root`, as [`quoted_path`]
/// quotes it, and as `(not quoted)` when the file lies outside `root`, so
/// the absolute path and any text that the manifest wrote where a path
/// belongs, such as a secret reference, stay out of the message.
pub(crate) fn starmap_invalid(file: &Path, root: &Path, name: &str, reason: &str) -> Unrunnable {
    let (relative, shown) = file_shown(file, root);
    Unrunnable {
        kind: UnrunnableKind::StarmapInvalid { file: relative },
        unit: Some(name.to_owned()),
        message: format!("the starmap file {shown} of {} {reason}", quoted(name)),
    }
}

/// Returns the path of the starmap file `file` relative to `root`, the
/// checkout that [`spec_of`] names it from, or `None` when it lies outside
/// `root`, with the path as a message names it: through [`quoted_path`],
/// or as `(not quoted)` when it lies outside `root`.
pub(super) fn file_shown(file: &Path, root: &Path) -> (Option<PathBuf>, String) {
    let relative = super::lexical(file)
        .strip_prefix(super::lexical(root))
        .ok()
        .map(Path::to_path_buf);
    let shown = relative.as_deref().map_or_else(
        || "(not quoted)".to_owned(),
        |path| quoted_path(path).to_string(),
    );
    (relative, shown)
}

/// Returns why a default starmap file that `found` describes is refused.
pub(crate) fn found_reason(found: StarmapFound) -> &'static str {
    match found {
        StarmapFound::Link => {
            "is a symbolic link or reaches outside the checkout through a linked directory, and a starmap file is a regular file inside the checkout"
        }
        StarmapFound::NotAFile => "is not a regular file",
        StarmapFound::Missing => "does not exist",
        StarmapFound::Unreadable => "cannot be checked, because its file type cannot be read",
    }
}

/// Returns the provided variables of `spec` whose kind is one of the two
/// providers', with their binds.
fn provided_variables(spec: &Spec) -> impl Iterator<Item = (&Name, &ProvidedRef)> {
    spec.variables().filter_map(|(name, variable)| {
        if let Source::Provided(reference) = variable.source()
            && [PORT_KIND, URL_KIND].contains(&reference.kind().as_str())
        {
            Some((name, reference))
        } else {
            None
        }
    })
}

/// Checks the bind of each provided variable of the starmap file of
/// `process`, named `name`, against the workspace's manifest, without
/// resolving any value. It needs no ports, so it runs before `up` gives the
/// workspace any. It admits each variable that [`skipped`] leaves unset.
///
/// [`skipped`]: fn@skipped
/// [`refusal`]: fn@refusal
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] for a file
/// that cannot be read or does not parse.
///
/// Returns each bind that names no port of the workspace, for the caller
/// to report with the binds of the other processes through [`refusal`].
pub(super) fn check(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Vec<RefusedBind>, Unrunnable> {
    let Some((spec, file)) = spec_of(inputs, name, process)? else {
        return Ok(Vec::new());
    };
    check_spec(inputs, name, process, &spec, &file).map(|checked| checked.refused)
}

/// What [`check_spec`] found: the variables that the plan leaves unset,
/// and the binds that it refuses.
struct Checked {
    /// The variables that the plan leaves unset, which the check admits.
    skipped: Vec<Skipped>,
    /// Each bind that names no port of the workspace, in the order of
    /// its variable.
    refused: Vec<RefusedBind>,
}

/// Checks the binds of `spec`, the starmap file `file` of `process`,
/// named `name`, through [`check_binds`], and returns the variables that
/// the plan leaves unset and every bind that it refuses.
fn check_spec(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    spec: &Spec,
    file: &Path,
) -> Result<Checked, Unrunnable> {
    let place = Place::of(inputs, name, process)?;
    let skipped = skipped(spec, &place);
    let neighbours = Neighbours::new(inputs, &place);
    let (port, url) = providers(neighbours)?;
    let refused = check_binds(spec, &[&port, &url])
        .into_iter()
        .filter(|failure| {
            !skipped
                .iter()
                .any(|skip| skip.variable == failure.name.as_str())
        })
        .map(|failure| {
            let unknown = provided_variables(spec)
                .find(|(variable, _)| **variable == failure.name)
                .and_then(|(variable, reference)| neighbours.found(variable, reference).err())
                .unwrap_or_else(|| Unknown {
                    target: BindTarget::Unread,
                    reason: failure.error.to_string(),
                });
            refused_bind(name, file, &failure.name, unknown)
        })
        .collect();
    Ok(Checked { skipped, refused })
}
