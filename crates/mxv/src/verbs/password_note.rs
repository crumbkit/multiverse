//! The notes of `mxv new` and `mxv add` about an origin whose sign-in details,
//! which may be a user name, a password or a token, mxv left out of the
//! workspace's clone.

use multiverse::{Checkout, Git, Mode, Workspaces, in_quotes};

/// Returns the note for the checkout `name`. This function is the only place
/// that holds the note's text, and the integration tests compare with it.
#[must_use]
pub fn password_note(name: &str) -> String {
    format!(
        "note: {}'s origin address contains sign-in details, which may be a user name, a password or a token. mxv left them out of the workspace's copy. If git needs them for a fetch or a push there, it uses your credential helper or asks you.",
        in_quotes(&name)
    )
}

/// Returns the note for each of `checkouts` that is a clone of the person's
/// repository whose origin holds sign-in details. mxv sets the clone's
/// origin without them, so git uses the person's credential helper or asks
/// the person when a fetch or a push in the clone needs them. A checkout
/// whose origin mxv cannot read again gets no note, and a dry run, which
/// clones nothing, gets none.
pub(super) fn password_notes<'a>(
    workspaces: &Workspaces<Git>,
    checkouts: impl IntoIterator<Item = &'a Checkout>,
    mode: Mode,
) -> Vec<String> {
    if mode == Mode::DryRun {
        return Vec::new();
    }
    checkouts
        .into_iter()
        .filter(|checkout| checkout.mirror().is_some())
        .filter_map(|checkout| Some((checkout, checkout.working_source()?)))
        .filter(|(_, source)| {
            workspaces
                .source_origin(source)
                .is_ok_and(|origin| origin.dropped_password())
        })
        .map(|(checkout, _)| password_note(&checkout.name))
        .collect()
}
