//! The lines that `mxv up` and `mxv restart` print before their first build:
//! each secret that no person approved, and that 1Password may ask for its
//! unlock. A person who reads them can answer and then leave.

use multiverse::{AskedSecret, BeforeBuilds, SecretSource, printable, spoken};

use crate::archive::counted;
use crate::run_failures::hints::joined;

/// Prints what `told` holds on standard error. `builds` says whether builds
/// follow, and `restart` whether the command stops the units first.
pub(crate) fn tell(told: &BeforeBuilds<'_>, builds: bool, restart: bool) {
    match told {
        BeforeBuilds::NotGranted(secrets) => crate::warn(&not_approved(secrets, restart)),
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

/// Returns one warning for each unit of `secrets`, which stand together, with
/// every secret of it that no person approved. A unit that requires one of them
/// does not start, or does not `restart`.
fn not_approved(secrets: &[AskedSecret], restart: bool) -> Vec<String> {
    secrets
        .chunk_by(|one, next| one.unit == next.unit)
        .map(|secrets| {
            let unit = secrets.first().map_or("", |asked| asked.unit.as_str());
            let so = match (secrets.iter().any(|asked| asked.required), secrets.len()) {
                (true, _) if restart => "it does not restart",
                (true, _) => "it does not start",
                (false, 1) => "it starts without it",
                (false, _) => "it starts without them",
            };
            let listed: Vec<String> = secrets.iter().map(wanted).collect();
            format!(
                "no person approved {} of {unit}, so {so}: {}",
                counted(secrets.len(), "secret", "secrets"),
                listed.join("; ")
            )
        })
        .collect()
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
