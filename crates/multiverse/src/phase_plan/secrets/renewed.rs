//! Reads the credentials of a unit's AWS profiles again, because they can
//! expire while the builds run.

use std::collections::BTreeMap;
use std::time::Instant;

use phase::SecretRead;
use starmap::Secret;

use super::{HostReader, SecretSource, UnitSecrets};
use crate::manifest::HostSource;
use crate::runs::ProcessNote;

/// What one AWS profile gives a unit now.
struct Profile<'a> {
    /// A source of the profile, whose words name it.
    source: &'a HostSource,
    /// Each variable that reads a field of it, with the field's value, or
    /// `None` when the profile gives none.
    variables: Vec<(&'a str, Option<Secret>)>,
}

/// Replaces in `values`, the values of `unit`, those of each AWS profile with
/// what the profile gives `reader` by `deadline`. The credentials of one
/// profile belong together, so they are replaced only when the profile gives
/// every variable that has a value and no other. Otherwise, such as when the
/// profile's session has expired, the first values stay, and the result holds a
/// warning about the profile, with no text of `aws`. `granted` is what the unit
/// may read.
pub(crate) fn renew(
    unit: &UnitSecrets,
    reader: &HostReader<'_>,
    granted: &[SecretRead],
    values: &mut [(String, Secret)],
    deadline: Instant,
) -> Vec<ProcessNote> {
    let mut profiles: BTreeMap<&str, Profile<'_>> = BTreeMap::new();
    for declared in &unit.declared {
        let SecretSource::Host(source @ HostSource::AwsProfile { profile, .. }) = &declared.source
        else {
            continue;
        };
        if declared.read().is_some_and(|read| granted.contains(&read)) {
            let fresh = reader.read(source, deadline).ok();
            let profile = profiles.entry(profile).or_insert_with(|| Profile {
                source,
                variables: Vec::new(),
            });
            profile.variables.push((declared.name.as_str(), fresh));
        }
    }
    let mut notes = Vec::new();
    for Profile { source, variables } in profiles.into_values() {
        let held = |variable: &str| values.iter().any(|(name, _)| name == variable);
        // An optional variable that has no value and gets none needs no word.
        if !variables.iter().any(|(variable, _)| held(variable)) {
            continue;
        }
        if !variables
            .iter()
            .all(|(variable, fresh)| fresh.is_some() == held(variable))
        {
            notes.push(kept(unit.unit(), source));
            continue;
        }
        for (variable, fresh) in variables {
            let held = values.iter_mut().find(|(name, _)| name == variable);
            if let (Some((_, value)), Some(fresh)) = (held, fresh) {
                *value = fresh;
            }
        }
    }
    notes
}

/// Returns the warning that the unit `unit` starts with the first credentials
/// of the profile that `source` names.
fn kept(unit: &str, source: &HostSource) -> ProcessNote {
    let described = source.described();
    let sign_in = source.sign_in().unwrap_or_default();
    ProcessNote::CredentialsKept {
        profile: source.reads().to_owned(),
        message: format!(
            "could not read {described} again after the builds, so {unit} starts with the credentials read before the builds, which may have expired; `{sign_in}` signs in again"
        ),
    }
}
