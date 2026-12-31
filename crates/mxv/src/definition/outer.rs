//! Reads the changes of a repository that may lie inside a checkout of a
//! workspace.

use std::path::{Path, PathBuf};

use multiverse::{Backend as _, Changes, Git};

use super::DefinitionFailure;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::verbs::store;

/// Returns the changes of the repository at `root`. mxv reads one inside a
/// checkout of a workspace through the git directory that the checkout keeps
/// for it, and refuses one for which the checkout keeps none.
pub(super) fn changes(environment: &Environment, root: &Path) -> Result<Changes, crumbkit::Error> {
    let (checkout, problem) = outer(environment, root);
    if let Some(checkout) = checkout {
        let inside = Git.changes_inside(&checkout, root);
        return Ok(inside.map_err(MxvFailure::from)?.ok_or_else(|| {
            DefinitionFailure::InsideCheckout {
                dir: root.display().to_string(),
                checkout: checkout.display().to_string(),
            }
        })?);
    }
    // Only a repository inside another one can be inside a checkout.
    let inside = |dir: &Path| dir.join(".git").symlink_metadata().is_ok();
    if let Some(problem) = problem
        && root.ancestors().skip(1).any(inside)
    {
        return Err(DefinitionFailure::OuterUnknown {
            dir: root.display().to_string(),
            problem: problem.to_string(),
        }
        .into());
    }
    Ok(Git.changes(root).map_err(MxvFailure::from)?)
}

/// Returns the checkout of a workspace whose folder holds `root`, or `None` when
/// no record names one or `root` is a checkout itself. Beside it is why mxv
/// cannot read a record, which can name another checkout.
fn outer(environment: &Environment, root: &Path) -> (Option<PathBuf>, Option<MxvFailure>) {
    let records = store(environment).and_then(|store| store.list().map_err(MxvFailure::from));
    let records = match records {
        Ok(records) => records,
        Err(problem) => return (None, Some(problem)),
    };
    let checkouts = records.workspaces.into_iter().flat_map(|one| one.checkouts);
    let mut outer = None;
    for checkout in checkouts {
        let path = checkout.path.canonicalize().unwrap_or(checkout.path);
        if path == root {
            return (None, None);
        }
        if root.starts_with(&path) {
            outer = Some(path);
        }
    }
    (
        outer,
        records.problems.into_iter().next().map(MxvFailure::from),
    )
}
