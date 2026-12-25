//! Asks a person at the terminal to grant the permissions and the secret
//! references that a start needs, before the command takes the workspace's
//! lock.

use crumbkit::Run;
use multiverse::{Granting, Manifest};

use super::Context;
use super::manifest::required_manifest;
use crate::failures::MxvFailure;
use crate::grants::{question, secret_question};
use crate::run_failures::RunFailure;

/// Asks the person at the terminal to grant the permissions that the units
/// `units` returns for the workspace's manifest ask for beyond the grant of
/// the workspace's repository, and the secret references they read, as
/// [`ask_person`] does. Without a terminal, with `--no-input`, or when a
/// coding agent runs mxv, it asks nothing, and the check under the lock
/// refuses the permissions and leaves out each unit whose required secret
/// no person granted.
///
/// # Errors
///
/// Returns the errors of [`ask_person`].
pub(super) fn ask_first(
    output: &mut Run,
    context: &Context,
    units: impl FnOnce(&Manifest) -> Vec<String>,
) -> Result<(), crumbkit::Error> {
    if output.no_input() || !crate::person_can_answer() {
        return Ok(());
    }
    ask_person(
        &mut |text| crate::ask(output, text),
        crate::screen(),
        context,
        units,
    )
}

/// Asks a person, by passing each question to `answer`, to grant the
/// permissions that the units `units` returns for the workspace's manifest
/// ask for beyond the grant of the workspace's repository, and adds them
/// to the grant on yes. Then it asks, in a second question, to let mxv
/// read each secret reference of those units that no person granted, and
/// adds them to the repository's secret grant on yes. It runs before the
/// command takes the workspace's lock for its builds and starts, so a
/// person who walks away from the question keeps no other command of the
/// workspace waiting. A workspace whose record holds no stable id gets one
/// first, saved under the lock, which it releases before it asks.
///
/// # Errors
///
/// Returns [`RunFailure::PermissionsNotGranted`] when the answer to the
/// permission question is not yes, [`MxvFailure::NotFound`] when the
/// record is gone once it holds the lock, the other failures of taking the
/// lock and saving the id, and the failures of reading or writing either
/// grant. An answer to the secret question that is not yes fails nothing
/// here; the units that need the secrets fail alone under the lock.
pub(super) fn ask_person(
    answer: &mut dyn FnMut(&str) -> bool,
    screen: crate::question::ending::Screen,
    context: &Context,
    units: impl FnOnce(&Manifest) -> Vec<String>,
) -> Result<(), crumbkit::Error> {
    // A manifest that cannot be read fails under the lock, as before.
    let Ok(manifest) = required_manifest(context) else {
        return Ok(());
    };
    let id = match &context.workspace.id {
        Some(id) => id.clone(),
        None => {
            let name = &context.workspace.name;
            let lock = context.runs.lock(name).map_err(MxvFailure::from)?;
            context
                .runs
                .stable_id(&lock, &context.store, name)
                .map_err(MxvFailure::from)?
        }
    };
    let names = units(&manifest);
    let granting = context
        .runs
        .granting(&id, &context.workspace, &manifest, &names)
        .map_err(MxvFailure::from)?;
    if let Granting::Asks(ask) = granting {
        let text = question(screen, ask.repository(), ask.paths(), ask.growth());
        if !answer(&text) {
            return Err(RunFailure::not_granted(
                context.workspace.name.as_str(),
                &ask,
                true,
                context.starting(),
            )
            .into());
        }
        context.runs.grant(&ask).map_err(MxvFailure::from)?;
    }
    // Secrets that cannot be compared ask nothing here, because the check
    // under the lock reports them.
    if let Ok(Ok(Some(ask))) =
        context
            .runs
            .secret_granting(&id, &context.workspace, &manifest, &names)
    {
        let text = secret_question(screen, &ask, &manifest);
        if answer(&text) {
            context.runs.grant_secrets(&ask).map_err(MxvFailure::from)?;
        }
    }
    Ok(())
}
