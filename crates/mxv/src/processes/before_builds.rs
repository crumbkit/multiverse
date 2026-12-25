//! The line that `mxv up` and `mxv restart` print before their first build when
//! 1Password may ask for its unlock. A person who reads it can answer and then
//! leave.

use multiverse::{BeforeBuilds, spoken};

use crate::run_failures::hints::joined;

/// Prints what `told` holds on standard error. `builds` says whether builds
/// follow.
pub(crate) fn tell(told: &BeforeBuilds<'_>, builds: bool) {
    match told {
        BeforeBuilds::Unlocking { units, wait } => {
            let when = if builds { " before the builds" } else { "" };
            crate::notice(&format!(
                "reading the secrets of {}{when}; 1Password may ask you to unlock it within {}",
                joined(units),
                spoken(*wait)
            ));
        }
        // The library marks the type non-exhaustive, and mxv has no words for
        // what a later version tells.
        _ => {}
    }
}
