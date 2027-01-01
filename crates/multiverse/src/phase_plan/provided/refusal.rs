//! The sentences that refuse a bind, the failure that lists refused binds,
//! and the optional binds that a start leaves unset with a note.

use std::path::Path;

use starmap::{Mode, Name, ProvidedRef, Spec, Unset};
use starmap_resolve::ProviderError;

use super::place::Place;
use super::target::Target;
use super::{LISTEN, NEED, URL_KIND, provided_variables};
use crate::manifest::deployed::{Deployed, table_name};
use crate::needs::Provider as NeedProvider;
use crate::phase_plan::{
    BindTarget, ProvidedBind, RefusedBind, RefusedBinds, Unrunnable, UnrunnableKind,
};
use crate::printable::in_quotes;
use crate::runs::ProcessNote;

/// A bind that names no port of the workspace: what it names and what is
/// wrong.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unknown {
    /// What the bind names.
    pub(crate) target: BindTarget,
    /// What is wrong, in a clause.
    pub(crate) reason: String,
}

impl Unknown {
    /// Returns the provider error that states the problem.
    pub(super) fn error(&self) -> ProviderError {
        ProviderError::new(self.reason.clone())
    }

    /// Returns how a refusal names what the bind asks for: the need, or
    /// the port of the unit. A bind that names no unit is phrased as the
    /// listen port of an empty unit name, as it was before the target was
    /// typed.
    fn phrase(&self) -> String {
        match &self.target {
            BindTarget::Need(need) => format!("the need {}", in_quotes(&need.name)),
            BindTarget::Unit { app, port, .. } => port_phrase(app, port),
            BindTarget::Deployed { .. } | BindTarget::Unread => port_phrase("", LISTEN),
        }
    }
}

/// Returns how a refusal names the port `port` of `app`: `the listen port
/// of` a unit when the bind names no port, and `the port` otherwise.
pub(super) fn port_phrase(app: &str, port: &str) -> String {
    if port == LISTEN {
        format!("the listen port of {}", in_quotes(app))
    } else {
        format!("the port {} of {}", in_quotes(port), in_quotes(app))
    }
}

/// Returns the failure of the required variable `variable` of the starmap
/// file `file` of `name`, whose bind names `found`, a unit and port of the
/// manifest that the workspace holds no host port for yet, as `reason`
/// says.
pub(super) fn unassigned(
    name: &str,
    file: &Path,
    variable: &Name,
    found: Target,
    reason: &str,
) -> Unrunnable {
    Unrunnable {
        message: format!(
            "the starmap file {} of `{name}` binds {} to {}, and {reason}",
            crate::printable::path_in_quotes(file),
            variable.as_str(),
            port_phrase(&found.app, &found.shown),
        ),
        kind: UnrunnableKind::ProvidedUnassigned(Box::new(ProvidedBind {
            variable: variable.as_str().to_owned(),
            app: found.app,
            port: found.shown,
        })),
        unit: Some(name.to_owned()),
    }
}

/// Returns the refused bind of the variable `variable` of the starmap file
/// `file` of `name`, which `unknown` describes.
pub(super) fn refused_bind(
    name: &str,
    file: &Path,
    variable: &Name,
    unknown: Unknown,
) -> RefusedBind {
    RefusedBind {
        message: format!(
            "the starmap file {} of `{name}` binds {} to {}, and {}",
            crate::printable::path_in_quotes(file),
            variable.as_str(),
            unknown.phrase(),
            unknown.reason
        ),
        unit: name.to_owned(),
        variable: variable.as_str().to_owned(),
        target: unknown.target,
        reason: unknown.reason,
    }
}

/// Returns the one failure that lists every bind of `binds`, or `None`
/// when `binds` is empty. Its unit is the first bind's process. Its
/// message is the first bind's sentence when it lists one bind, and says
/// how many it lists otherwise.
pub(in crate::phase_plan) fn refusal(binds: Vec<RefusedBind>) -> Option<Unrunnable> {
    let binds = RefusedBinds::sorted(binds)?;
    let first = binds.first();
    let message = if binds.len() == 1 {
        first.message.clone()
    } else {
        format!(
            "{} provided variables of the workspace's starmap files bind units or ports that the workspace does not have",
            binds.len()
        )
    };
    Some(Unrunnable {
        unit: Some(first.unit.clone()),
        message,
        kind: UnrunnableKind::ProvidedUnknown(Box::new(binds)),
    })
}

/// A provided variable that the plan leaves unset, because the spec marks
/// it optional in local mode and its bind names a unit of a checkout that
/// the workspace does not have, or a need whose repository the workspace
/// has no checkout of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skipped {
    /// The variable.
    pub(crate) variable: String,
    /// The checkout that its bind names, or the folder that a checkout of
    /// the need's repository would have.
    pub(crate) checkout: String,
    /// The need that the bind names and the origin of its repository, without
    /// an SSH user other than `git`, or `None` when the bind names a unit.
    pub(crate) need: Option<(String, String)>,
    /// The deployed table that the bind reaches and that gives no URL for
    /// the variable, or `None` when the bind reaches no deployed table.
    pub(crate) deployed: Option<String>,
}

impl Skipped {
    /// Returns the note that tells the person about the skip.
    pub(crate) fn note(&self) -> ProcessNote {
        ProcessNote::ProvidedSkipped {
            message: match (&self.deployed, &self.need) {
                (Some(table), _) => format!(
                    "left {} unset, because {table} gives no URL for it",
                    self.variable
                ),
                (None, None) => format!(
                    "left {} unset, because the workspace has no checkout {}",
                    self.variable,
                    in_quotes(&self.checkout)
                ),
                (None, Some((need, origin))) => format!(
                    "left {} unset, because the workspace has no checkout of {origin}, which the need {need} names",
                    self.variable,
                    need = in_quotes(&need),
                    origin = in_quotes(&origin)
                ),
            },
            variable: self.variable.clone(),
            checkout: self.checkout.clone(),
        }
    }
}

/// Returns the provided variables of `spec` that the plan leaves unset at
/// `place`.
pub(super) fn skipped(spec: &Spec, place: &Place) -> Vec<Skipped> {
    provided_variables(spec)
        .filter(|(name, _)| {
            spec.variables().any(|(variable, declared)| {
                variable == *name
                    && !matches!(declared.unset().in_mode(Mode::Local), Unset::Required)
            })
        })
        .filter_map(|(name, reference)| {
            let named = match (
                reference.qualifier("process"),
                reference.qualifier("app"),
                reference.qualifier(NEED),
            ) {
                (Some(named), None, None) | (None, Some(named), None) => named,
                (None, None, Some(need)) if reference.qualifier("port").is_none() => {
                    return skipped_need(place, name, reference, need);
                }
                _ => return None,
            };
            let (checkout, _) = named.split_once('/')?;
            if let Some(deployed) = place.deployed_folder(checkout) {
                return without_url(place, name, reference, deployed).map(|table| Skipped {
                    variable: name.as_str().to_owned(),
                    checkout: checkout.to_owned(),
                    need: None,
                    deployed: Some(table),
                });
            }
            (!place.checkouts.iter().any(|known| known == checkout)).then(|| Skipped {
                variable: name.as_str().to_owned(),
                checkout: checkout.to_owned(),
                need: None,
                deployed: None,
            })
        })
        .collect()
}

/// Returns the skip of the optional variable `name`, whose bind names `need`,
/// when the need names a repository that the workspace has no checkout of.
fn skipped_need(
    place: &Place,
    name: &Name,
    reference: &ProvidedRef,
    need: &str,
) -> Option<Skipped> {
    let NeedProvider::Repo(origin) = &place.need(need)?.provider else {
        return None;
    };
    if let Some(deployed) = place.deployed_of(origin) {
        return without_url(place, name, reference, deployed).map(|table| Skipped {
            variable: name.as_str().to_owned(),
            checkout: deployed.folder.clone(),
            need: Some((need.to_owned(), origin.without_another_user())),
            deployed: Some(table),
        });
    }
    place.checkout_of(origin).is_none().then(|| Skipped {
        variable: name.as_str().to_owned(),
        checkout: origin.folder().unwrap_or_default(),
        need: Some((need.to_owned(), origin.without_another_user())),
        deployed: None,
    })
}

/// Returns `[deployed.<folder>] of <file>` for `deployed`, or
/// `a [deployed.*] table of <file>` when its folder is not quotable, when
/// `reference` is a `multiverse/url` bind that gives no URL for `name`.
fn without_url(
    place: &Place,
    name: &Name,
    reference: &ProvidedRef,
    deployed: &Deployed,
) -> Option<String> {
    (reference.kind().as_str() == URL_KIND && deployed.url_for(&place.consumers, name).is_none())
        .then(|| {
            format!(
                "{} of {}",
                table_name(&deployed.folder),
                in_quotes(&deployed.file.display())
            )
        })
}
