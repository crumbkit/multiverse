//! Asks a person at the terminal to approve the secret references that a start
//! needs, before the command takes the workspace's lock.

use crumbkit::Run;
use multiverse::Manifest;
use multiverse::phase::WorkspaceId;

use super::Context;
use super::manifest::required_manifest;
use crate::failures::MxvFailure;
use crate::grants::{Waits, grant_all, question};
use crate::question::Question;
use crate::question::ending::Screen;
use crate::run_failures::Unfinished;

/// Asks the person at the terminal to approve the secret references that the
/// units `units` returns for the workspace's manifest read, as [`ask_person`]
/// does. Without a terminal, with `--no-input`, or when a coding agent runs
/// mxv, it asks nothing, and the check under the lock leaves out each unit
/// whose required secret no person granted.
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
        &mut |question| crate::ask(output, question),
        crate::screen(),
        context,
        units,
    )
}

/// Returns the stable id of the workspace of `context`. A record that holds none
/// gets one, saved under the workspace's lock, which this releases.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when the record is gone once this holds the
/// lock, and the other failures of taking the lock and saving the id.
pub(crate) fn saved_id(context: &Context) -> Result<WorkspaceId, MxvFailure> {
    if let Some(id) = &context.workspace.id {
        return Ok(id.clone());
    }
    let name = &context.workspace.name;
    let lock = context.runs.lock(name)?;
    Ok(context.runs.stable_id(&lock, &context.store, name)?)
}

/// Asks a person one question, by passing it to `answer`: to let mxv read each
/// secret reference of the units `units` returns for the workspace's manifest
/// that no person granted. The question names only the repositories that ask.
/// On yes it adds, for one repository after another, the references to its
/// secret grant. It runs before the command takes the workspace's lock for its
/// builds and starts, so a person who walks away from the question keeps no
/// other command of the workspace waiting. A workspace whose record holds no
/// stable id gets one first, saved under the lock, which it releases before it
/// asks.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when the record is gone once it holds the
/// lock, the other failures of taking the lock and saving the id, and
/// [`Unfinished`], which names what was granted, when a secret grant cannot be
/// written. An answer that is not yes fails nothing here; the units that need
/// the secrets fail alone under the lock.
pub(super) fn ask_person(
    answer: &mut dyn FnMut(&Question) -> bool,
    screen: Screen,
    context: &Context,
    units: impl FnOnce(&Manifest) -> Vec<String>,
) -> Result<(), crumbkit::Error> {
    // A manifest that cannot be read fails under the lock, as before.
    let Ok(manifest) = required_manifest(context) else {
        return Ok(());
    };
    let id = saved_id(context)?;
    let names = units(&manifest);
    let (runs, workspace) = (&context.runs, &context.workspace);
    // A secret grant file that cannot be read keeps only its own repository's
    // secrets out of the question. The units that need them fail under the lock,
    // and so does a plan that cannot be made.
    let secrets = runs.secret_granting(&id, workspace, &manifest, &names);
    let secrets = secrets.map(|found| found.asks).unwrap_or_default();
    let waits = Waits::of(workspace, secrets);
    if waits.is_empty() {
        return Ok(());
    }
    if answer(&question(screen, &waits)) {
        return Ok(grant_all(runs, &waits).map_err(Unfinished::from)?);
    }
    // Only the units that need a secret stay out, as without a person.
    Ok(())
}
