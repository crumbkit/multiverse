//! The values that phase compares to notice that one changed since it
//! started a host process: those that mxv itself sets for the process.
//!
//! They are the manifest's `env`, the port variables, the variables of the
//! services that the process needs and the provided variables of its starmap
//! file. phase keeps a keyed digest of them in its run record, so none of
//! them may hold a secret:
//!
//! - A service's variables are rendered with a login that has no password, so
//!   `PGPASSWORD` and the password in a database's URL read `<password>`. A
//!   new password restarts the process through the `secret-fingerprint` input
//!   of its plan.
//! - A provided variable whose value starmap holds as a secret is left out.
//! - The secret and generated variables of the starmap file are left out.
//!
//! A variable passed through from the caller's shell is left out unless the
//! manifest or the starmap file sets it, so an `up` from another terminal
//! restarts nothing. The proxy's `MXV_` variables are left out too.

use std::collections::BTreeMap;

use super::Inputs;
use super::provided::Provided;
use crate::manifest::Process;
use crate::redacted::Redacted;
use crate::service::Login;

/// Returns the values that phase compares for `process`, by variable name,
/// which its plan names in [`phase::ProcessPlan::compared`]. `provided` holds
/// its provided variables, `login` is the one that it uses for its services,
/// and `secrets` names its secret and generated variables. A later source
/// replaces an earlier one of the same name, as in the variables that the
/// process receives.
pub(super) fn compared(
    inputs: &Inputs<'_>,
    process: &Process,
    provided: &Provided,
    login: &Login,
    secrets: &[String],
) -> BTreeMap<String, Redacted> {
    let mut values: BTreeMap<String, Redacted> = provided
        .values
        .iter()
        .filter(|(variable, _)| !provided.secret.contains(*variable))
        .map(|(variable, value)| (variable.clone(), Redacted::new(value.clone())))
        .collect();
    for (variable, value) in &process.env {
        values.insert(variable.clone(), value.render(inputs.ports));
    }
    let serviced =
        inputs
            .manifest
            .service_variables(process, inputs.ports, &login.without_password());
    for (variable, value) in serviced {
        values.insert(variable, Redacted::new(value));
    }
    for (variable, port) in &process.ports {
        if let Some(number) = inputs.ports.get(port) {
            values.insert(variable.clone(), Redacted::new(number.to_string()));
        }
    }
    values.retain(|variable, _| !secrets.contains(variable));
    values
}
