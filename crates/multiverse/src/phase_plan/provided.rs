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
//! [`Place`] turns them into the merged manifest's prefixed names.
//! [`PortProvider`] gives the host port that the workspace holds for that
//! port. [`UrlProvider`] gives the URL of the proxy's route of that port, or
//! `http://127.0.0.1:<port>` when the proxy serves no route of it.
//!
//! A bind can name a need in place of a unit, with `need` alone, such as
//! `{ provided = "multiverse/url", need = "dispatcher-http" }`. The need
//! is a `[needs.<name>]` table of the manifest file that declares the
//! process, which [`crate::needs`] parsed. Its `repo` chooses the checkout
//! whose mirror's key below the mirror directory is the origin's key. Its
//! `from` names a port of that checkout, or a unit whose listen port the
//! bind names. A required bind to a need whose repository has no checkout is
//! refused with the repository's origin, and an optional one is left unset.
//! Every origin that reaches a message, a field or a recovery is redacted,
//! so a password in a need's URL never reaches mxv's output.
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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use starmap::{
    Bindings, Bound, Mode, Name, ProvidedRef, Source, Spec, SpecError, SpecProblemKind, Unset,
};
use starmap_resolve::{Context, Places, ResolveProblem, check_binds, resolve};

use super::{BindTarget, Inputs, RefusedBind, Unrunnable, UnrunnableKind, placed};
use crate::manifest::{Process, StarmapFound};
use crate::name::{quoted, quoted_path};
use crate::needs::{Met, ProvidedVariable};

mod place;
mod providers;
mod refusal;
mod target;
#[cfg(test)]
mod tests;

use place::Place;
pub(super) use place::{consumers, known};
use providers::{Neighbours, providers};
pub(crate) use refusal::Skipped;
pub(super) use refusal::refusal;
use refusal::{Unknown, refused_bind, skipped, unassigned};
use target::Found;
pub(crate) use target::unit_ports;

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

/// How long the resolution of one process's provided variables may take.
/// No provider waits on anything, so it ends well within it.
const RESOLVE_WAIT: Duration = Duration::from_secs(5);

/// The provided variables of a process: the value of each by variable
/// name, those that the plan leaves unset, and how the plan met each.
#[derive(Debug, Default)]
pub(in crate::phase_plan) struct Provided {
    /// The value of each variable that resolved, by variable name.
    pub(in crate::phase_plan) values: BTreeMap<String, String>,
    /// The names in `values` whose value starmap holds as a secret, such as
    /// one that the starmap file does not let mxv show.
    pub(in crate::phase_plan) secret: BTreeSet<String>,
    /// The variables that the plan leaves unset, because each is optional
    /// and its bind names a checkout that the workspace does not have.
    pub(in crate::phase_plan) skipped: Vec<Skipped>,
    /// Each provided variable of the starmap file, in name order, with the
    /// unit and port that met it or [`Met::Unset`], for the needs plan.
    pub(in crate::phase_plan) met: Vec<ProvidedVariable>,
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
    let (file, named) = starmap_file(inputs.checkout, process);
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
/// whose checkout is `root`, which `reason` says.
pub(crate) fn starmap_invalid(file: &Path, root: &Path, name: &str, reason: &str) -> Unrunnable {
    let (relative, shown) = file_shown(file, root);
    Unrunnable {
        kind: UnrunnableKind::StarmapInvalid { file: relative },
        unit: Some(name.to_owned()),
        message: format!("the starmap file {shown} of {} {reason}", quoted(name)),
    }
}

/// Returns the path of the starmap file `file` relative to `root`, or `None`
/// when it lies outside `root`, with the path as a message names it.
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

/// Returns `ports` as a list of names in backticks, or `none`.
fn port_list(ports: &BTreeSet<&str>) -> String {
    if ports.is_empty() {
        return "none".to_owned();
    }
    ports
        .iter()
        .map(|port| format!("`{port}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns why the starmap file `text` does not parse, as `error` says,
/// with each problem named by its line and its kind's code.
///
/// The text holds no problem's own message, because starmap quotes the
/// value that a problem is about, which may be a secret's reference.
pub(crate) fn not_parsed(text: &str, error: &SpecError) -> String {
    let mut seen = BTreeSet::new();
    let problems: Vec<String> = error
        .problems()
        .iter()
        .map(|problem| {
            let span = problem.span();
            let kind = problem.kind();
            let code = kind.code();
            if kind == SpecProblemKind::TooLarge || span == (0..0) {
                code.to_owned()
            } else {
                format!("line {} ({code})", line_of(text, span.start))
            }
        })
        .filter(|named| seen.insert(named.clone()))
        .collect();
    format!("does not parse: {}", problems.join(", "))
}

/// Returns the line, counted from 1, that holds the byte `at` of `text`.
fn line_of(text: &str, at: usize) -> usize {
    let before = text.as_bytes().get(..at).unwrap_or(text.as_bytes());
    before.iter().filter(|byte| **byte == b'\n').count() + 1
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

/// Reports whether `spec` requires the variable `name` in local mode.
fn is_required(spec: &Spec, name: &Name) -> bool {
    spec.variables().any(|(variable, declared)| {
        variable == name && matches!(declared.unset().in_mode(Mode::Local), Unset::Required)
    })
}

/// Checks the binds of `spec` at `place` and returns the variables that the
/// plan leaves unset and every bind that it refuses.
fn check_spec(
    inputs: &Inputs<'_>,
    name: &str,
    place: &Place,
    spec: &Spec,
    file: &Path,
) -> Result<(Vec<Skipped>, Vec<RefusedBind>), Unrunnable> {
    let skipped = skipped(spec, place);
    let neighbours = Neighbours::new(inputs, place);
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
    Ok((skipped, refused))
}

/// Returns the value of each provided variable of `process`, named `name`,
/// reading its starmap file if present.
#[cfg(test)]
pub(in crate::phase_plan) fn values(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Provided, Unrunnable> {
    let Some((spec, file)) = spec_of(inputs, name, process)? else {
        return Ok(Provided::default());
    };
    values_of_spec(inputs, name, process, &spec, &file)
}

/// Returns the value of each provided variable of the already-parsed `spec`
/// (from `file`) of `process`, named `name`, by variable name, and the
/// variables that `skipped` leaves unset.
pub(in crate::phase_plan) fn values_of_spec(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    spec: &Spec,
    file: &Path,
) -> Result<Provided, Unrunnable> {
    let (source, _) = placed(inputs, name, process)?;
    let place = Place::of(inputs, name, process)?;
    let (skipped, refused) = check_spec(inputs, name, &place, spec, file)?;
    if let Some(failure) = refusal(refused) {
        return Err(failure);
    }
    let wanted: BTreeMap<&Name, &ProvidedRef> = provided_variables(spec).collect();
    if wanted.is_empty() {
        return Ok(Provided::default());
    }
    let neighbours = Neighbours::new(inputs, &place);
    let (port, url) = providers(neighbours)?;
    // No caller value is passed, because a provider of each kind is
    // registered and a provided variable never takes the caller's value
    // then.
    let caller = Bindings::new();
    let context = Context::new(
        Places::new(source),
        &caller,
        crate::clock::now() + RESOLVE_WAIT,
    )
    .provider(&port)
    .provider(&url);
    let resolution = resolve(spec, Mode::Local, &context);
    let mut wrong = Vec::new();
    let mut unassigned_first = None;
    for failure in &resolution.failures {
        let Some(reference) = wanted.get(&failure.name) else {
            continue;
        };
        if !is_required(spec, &failure.name) {
            continue;
        }
        let reason = if let ResolveProblem::Provider(error) = &failure.problem {
            error.to_string()
        } else {
            "starmap could not resolve it".to_owned()
        };
        match neighbours.found(&failure.name, reference) {
            Err(unknown) => wrong.push(refused_bind(name, file, &failure.name, unknown)),
            Ok(Found::Local(found)) => {
                unassigned_first
                    .get_or_insert_with(|| unassigned(name, file, &failure.name, found, &reason));
            }
            Ok(Found::Deployed(deployed)) => wrong.push(refused_bind(
                name,
                file,
                &failure.name,
                Unknown {
                    target: BindTarget::Deployed {
                        folder: deployed.folder,
                    },
                    reason,
                },
            )),
        }
    }
    if let Some(failure) = refusal(wrong).or(unassigned_first) {
        return Err(failure);
    }
    let values: BTreeMap<String, String> = resolution
        .bindings
        .iter()
        .filter(|(variable, _)| wanted.contains_key(variable))
        .filter_map(|(variable, bound)| {
            let value = if let Bound::Plain(raw) = bound {
                raw.clone().into_string().ok()?
            } else if let Bound::Secret(secret) = bound {
                secret.expose().to_owned()
            } else {
                return None;
            };
            Some((variable.as_str().to_owned(), value))
        })
        .collect();
    let secret = resolution
        .bindings
        .iter()
        .filter(|(_, bound)| matches!(bound, Bound::Secret(_)))
        .map(|(variable, _)| variable.as_str().to_owned())
        .filter(|variable| values.contains_key(variable))
        .collect();
    let met = wanted
        .iter()
        .map(|(variable, reference)| {
            let met = match neighbours.found(variable, reference) {
                Ok(Found::Local(found)) if values.contains_key(variable.as_str()) => Met::Port {
                    checkout: found
                        .app
                        .split_once('/')
                        .map(|(checkout, _)| checkout.to_owned()),
                    unit: found.unit,
                    port: found.port,
                },
                Ok(Found::Deployed(deployed)) if values.contains_key(variable.as_str()) => {
                    Met::Deployed {
                        folder: deployed.folder,
                        repo: deployed.repo,
                        url: deployed.url,
                    }
                }
                Ok(_) | Err(_) => Met::Unset,
            };
            ProvidedVariable {
                variable: variable.as_str().to_owned(),
                required: is_required(spec, variable),
                met,
            }
        })
        .collect();
    Ok(Provided {
        values,
        secret,
        skipped,
        met,
    })
}
