//! The variables that the plan of a host process or a task names.

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};

use phase::ProcessPlan;

use super::PASSED_THROUGH;
use crate::redacted::Redacted;

/// Names in `process` every variable that it receives: those of `vars`,
/// which have values, those of `secrets`, and each one of
/// [`PASSED_THROUGH`].
///
/// Each passed-through variable that is not in `set`, the variables that
/// mxv or the manifest sets, is optional, so the plan names the same
/// variables whatever the caller's environment holds, and the source leaves
/// out those it lacks. Each secret is optional in the plan too, so a build,
/// `exec` or task, which receives no secret, starts without it, and `up`
/// leaves out a unit whose required secret has no value before phase starts
/// it.
pub(super) fn name_variables<Name: Borrow<str> + Ord>(
    process: &mut ProcessPlan,
    vars: &BTreeMap<String, Redacted>,
    set: &BTreeSet<Name>,
    secrets: &[String],
) {
    process.optional_env = PASSED_THROUGH
        .iter()
        .filter(|name| !set.contains(**name))
        .map(|name| (*name).to_owned())
        .chain(secrets.iter().cloned())
        .collect();
    process.env = vars.keys().chain(&process.optional_env).cloned().collect();
}
