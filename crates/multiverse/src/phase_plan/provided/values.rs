//! Resolves the provided variables of a process, once its binds passed the
//! check.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use starmap::{Bindings, Bound, Mode, Name, ProvidedRef, Spec, Unset};
use starmap_resolve::{Context, Places, ResolveProblem, resolve};

use super::place::Place;
use super::providers::{Neighbours, providers};
use super::refusal::{Unknown, refusal, refused_bind, unassigned};
use super::skipped::Skipped;
use super::target::Found;
use super::{Checked, check_spec, provided_variables, spec_of};
use crate::manifest::Process;
use crate::needs::{Met, ProvidedVariable};
use crate::phase_plan::{BindTarget, Inputs, Unrunnable, placed};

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

/// Returns the value of each provided variable of the starmap file of
/// `process`, named `name`, by variable name, and the variables that
/// [`skipped`] leaves unset. A variable that the spec marks optional and
/// whose port has no host port yet is left out too, with no note.
///
/// # Errors
///
/// Returns the errors of [`check`], [`Unrunnable`] of
/// [`UnrunnableKind::ProvidedUnknown`] that lists every bind that
/// [`check`] refuses, and of [`UnrunnableKind::ProvidedUnassigned`] for
/// the first required variable whose port has no host port.
///
/// [`check`]: super::check
/// [`skipped`]: fn@super::skipped
/// [`UnrunnableKind::ProvidedUnknown`]: crate::phase_plan::UnrunnableKind::ProvidedUnknown
/// [`UnrunnableKind::ProvidedUnassigned`]: crate::phase_plan::UnrunnableKind::ProvidedUnassigned
pub(in crate::phase_plan) fn values(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Provided, Unrunnable> {
    let Some((spec, file)) = spec_of(inputs, name, process)? else {
        return Ok(Provided::default());
    };
    let Checked { skipped, refused } = check_spec(inputs, name, process, &spec, &file)?;
    if let Some(failure) = refusal(refused) {
        return Err(failure);
    }
    let wanted: BTreeMap<&Name, &ProvidedRef> = provided_variables(&spec).collect();
    if wanted.is_empty() {
        return Ok(Provided::default());
    }
    let (source, _) = placed(inputs, name, process)?;
    let place = Place::of(inputs, name, process)?;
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
    let resolution = resolve(&spec, Mode::Local, &context);
    let mut wrong = Vec::new();
    let mut unassigned_first = None;
    for failure in &resolution.failures {
        let Some(reference) = wanted.get(&failure.name) else {
            continue;
        };
        if !is_required(&spec, &failure.name) {
            continue;
        }
        let reason = if let ResolveProblem::Provider(error) = &failure.problem {
            error.to_string()
        } else {
            "starmap could not resolve it".to_owned()
        };
        match neighbours.found(&failure.name, reference) {
            Err(unknown) => wrong.push(refused_bind(name, &file, &failure.name, unknown)),
            // The bind names a unit and a port of the manifest, and the
            // workspace holds no host port for that port yet.
            Ok(Found::Local(found)) => {
                unassigned_first
                    .get_or_insert_with(|| unassigned(name, &file, &failure.name, found, &reason));
            }
            // A deployed provider gives its URL without waiting on
            // anything, so starmap failed it for a reason of its own.
            Ok(Found::Deployed(deployed)) => wrong.push(refused_bind(
                name,
                &file,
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
                required: is_required(&spec, variable),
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

/// Reports whether `spec` requires the variable `name` in local mode.
fn is_required(spec: &Spec, name: &Name) -> bool {
    spec.variables().any(|(variable, declared)| {
        variable == name && matches!(declared.unset().in_mode(Mode::Local), Unset::Required)
    })
}
