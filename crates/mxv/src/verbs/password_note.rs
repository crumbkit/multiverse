//! The notes of `mxv new` and `mxv add` about an origin whose password mxv
//! left out of the workspace's clone.

use multiverse::{Backend as _, Checkout, Git, Mode};

/// Returns the note for the checkout `name`. This function is the only place
/// that holds the note's text, and the integration tests compare with it.
#[must_use]
pub fn password_note(name: &str) -> String {
    format!(
        "note: the origin of {} holds a password, which mxv left out of the workspace's copy of the origin. When you fetch or push in the workspace, git asks your credential helper for the password.",
        multiverse::printable(name)
    )
}

/// Returns the note for each of `checkouts` that is a clone of the person's
/// repository whose origin holds a password. mxv sets the clone's origin
/// without the password, so a fetch or a push in the clone asks git's
/// credential helper for it. A checkout whose origin mxv cannot read again
/// gets no note, and a dry run, which clones nothing, gets none.
pub(super) fn password_notes<'a>(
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
            Git.origin_url(source)
                .is_ok_and(|origin| origin.dropped_password())
        })
        .map(|(checkout, _)| password_note(&checkout.name))
        .collect()
}
