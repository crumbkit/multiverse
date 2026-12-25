//! The lines that `mxv up` and `mxv restart` print before their first build,
//! and once more after the builds when an approval is gone or a file changed:
//! each secret that no person approved, and that 1Password may ask for its
//! unlock. A person who reads them can answer and then leave.

use multiverse::{AskedSecret, BeforeBuilds, SecretSource, Unapproved, printable, spoken};

use crate::archive::counted;
use crate::run_failures::hints::joined;

/// Prints what `told` holds on standard error. `builds` says whether builds
/// follow, and `restart` whether the command stops the units first.
pub(crate) fn tell(told: &BeforeBuilds<'_>, builds: bool, restart: bool) {
    match told {
        BeforeBuilds::NotGranted(units) => crate::warn(&not_approved(units, restart)),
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

/// Returns one warning for each of `units`, with every secret of it that no
/// person approved and what becomes of the unit. `restart` says that the
/// command stops the units first.
fn not_approved(units: &[Unapproved<'_>], restart: bool) -> Vec<String> {
    units
        .iter()
        .map(|unapproved| {
            let secrets = unapproved.secrets;
            let unit = secrets.first().map_or("", |asked| asked.consumer.entry());
            let listed: Vec<String> = secrets.iter().map(wanted).collect();
            format!(
                "no person approved {} of {unit}, {}: {}",
                counted(secrets.len(), "secret", "secrets"),
                becomes(unapproved, restart),
                listed.join("; ")
            )
        })
        .collect()
}

/// Returns what becomes of the unit of `unapproved`, in a clause. A unit that
/// requires none of the secrets can stay out for another reason, such as a unit
/// that it depends on.
fn becomes(unapproved: &Unapproved<'_>, restart: bool) -> &'static str {
    let required = unapproved.secrets.iter().any(|asked| asked.required);
    match (required, unapproved.starts, unapproved.runs) {
        (false, true, _) if unapproved.secrets.len() == 1 => "so it starts without it",
        (false, true, _) => "so it starts without them",
        (true, _, true) if restart => "so it does not restart",
        (true, _, true) => "so it keeps running as it is",
        (true, _, false) => "so it does not start",
        (false, false, true) => "which keeps running as it is",
        (false, false, false) => "which does not start for another reason",
    }
}

/// Returns the variable of `asked` and where its value comes from, such as
/// `TOKEN from "op://vault/item/field" in 1password`, with the control
/// characters of the reference escaped.
pub(crate) fn wanted(asked: &AskedSecret) -> String {
    format!("{} from {}", asked.variable, origin(&asked.source))
}

/// Returns where the value of `source` comes from, as the question about its
/// approval says it, with the control characters escaped.
pub(crate) fn origin(source: &SecretSource) -> String {
    printable(&source.granted_words())
}
