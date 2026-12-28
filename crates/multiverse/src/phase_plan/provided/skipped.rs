//! Finds the binds that a start leaves out, and writes the note of each.

use starmap::{Mode, Name, ProvidedRef, Spec, Unset};

use super::place::Place;
use super::{NEED, URL_KIND, provided_variables};
use crate::manifest::deployed::{Deployed, table_name};
use crate::needs::Provider as NeedProvider;
use crate::printable::in_quotes;
use crate::runs::ProcessNote;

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
    /// the variable, as `[deployed.<folder>] of <file>` or
    /// `a [deployed.*] table of <file>`, or `None` when
    /// the bind reaches no deployed table.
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
/// `place`: each that is optional in local mode and whose bind names
/// `<checkout>/<unit>` with only one of `process` and `app`, where the
/// workspace has no checkout `<checkout>`, or names with `need` alone a
/// need whose repository the workspace has no checkout of. A
/// `multiverse/url` bind that reaches a deployed table that gives no URL
/// for its variable is skipped too. A required variable is never skipped,
/// and a bind whose checkout is present gets the usual checks.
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

/// Returns the skip of the optional variable `name`, whose bind names the
/// need `need`, when the need names a repository that the workspace has
/// no checkout of, or `None` otherwise.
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
/// `a [deployed.*] table of <file>` when its folder is not quotable, the
/// table that the `multiverse/url` bind `reference` of `name` reaches,
/// when it gives no URL for `name`, or `None` when it gives one or the
/// bind is of another kind, which the plan checks as usual.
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
