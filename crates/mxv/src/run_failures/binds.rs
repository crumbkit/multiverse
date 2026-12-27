//! The `binds` field of a `provided_unknown` failure, which describes each
//! refused bind by what it names, and the `failures` field of a plan whose
//! checks failed.

use crumbkit::FieldValue;
use multiverse::{BindTarget, RefusedBind};

use crate::failures::shown;

/// The port that the `binds` field names for a bind that names no unit's
/// port, as mxv's refusals have always shown it.
const LISTEN: &str = "listen";

/// Returns the unit and port that `target` names, or an empty unit and
/// the port `listen` when it names no unit.
pub(super) fn unit_port(target: &BindTarget) -> (&str, &str) {
    match target {
        BindTarget::Unit { app, port, .. } => (app, port),
        // A target added after this mxv names no unit either.
        BindTarget::Need(_) | BindTarget::Deployed { .. } | BindTarget::Unread | _ => ("", LISTEN),
    }
}

/// Returns the object of the `binds` field that describes `bind`. The
/// object keeps one shape for every target: a bind that names no unit has
/// an empty `app` and the port `listen`, and a bind that names no need has
/// no `need`, `repo` or `file`.
pub(super) fn refused_bind(bind: &RefusedBind) -> FieldValue<'_> {
    let (app, port) = unit_port(&bind.target);
    let (checkout, need) = match &bind.target {
        BindTarget::Unit { checkout, .. } => (checkout.as_deref(), None),
        BindTarget::Need(need) => (need.deployed.as_deref(), Some(&**need)),
        BindTarget::Deployed { folder } => (Some(folder.as_str()), None),
        BindTarget::Unread | _ => (None, None),
    };
    FieldValue::object([
        ("unit", FieldValue::from(&bind.unit)),
        ("variable", FieldValue::from(&bind.variable)),
        ("app", FieldValue::from(app)),
        ("port", FieldValue::from(port)),
        // A checkout that a message would not quote, such as the folder of
        // a `[deployed.*]` table shaped like a token, is left out.
        (
            "checkout",
            FieldValue::from(checkout.filter(|checkout| multiverse::is_quotable(checkout))),
        ),
        (
            "need",
            FieldValue::from(need.map(|need| need.name.as_str())),
        ),
        (
            "repo",
            FieldValue::from(
                need.and_then(|need| need.missing_repo.as_ref())
                    .map(|repo| repo.origin.without_another_user()),
            ),
        ),
        ("file", FieldValue::from(need.map(|need| shown(&need.file)))),
        ("reason", FieldValue::from(&bind.reason)),
    ])
}

/// Returns the object of the `failures` field that describes `failure`.
pub(super) fn check_failure(failure: &multiverse::needs::CheckFailure) -> FieldValue<'_> {
    FieldValue::object([
        ("check", FieldValue::from(failure.check.name())),
        ("unit", FieldValue::from(&failure.unit)),
        ("variable", FieldValue::from(failure.variable.as_deref())),
        ("reason", FieldValue::from(&failure.reason)),
    ])
}
