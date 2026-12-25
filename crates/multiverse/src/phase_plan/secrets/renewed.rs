//! Reads the credentials of a unit's AWS profiles again, because they can
//! expire while the builds run.

use std::collections::BTreeMap;

use phase::SecretRead;
use starmap::Secret;

use super::{HostReader, SECRET_WAIT, SecretSource, UnitSecrets};
use crate::clock;
use crate::manifest::HostSource;

/// Replaces in `values`, the values of `unit`, those of each AWS profile with
/// what the profile gives `reader` now. The credentials of one profile belong
/// together, so they are replaced only when the profile gives every variable
/// that has a value and no other. Otherwise, such as when the profile's session
/// has expired, the first values stay. `granted` is what the unit may read.
pub(crate) fn renew(
    unit: &UnitSecrets,
    reader: &HostReader<'_>,
    granted: &[SecretRead],
    values: &mut [(String, Secret)],
) {
    let deadline = clock::now() + SECRET_WAIT;
    let mut profiles: BTreeMap<&str, Vec<(&str, Option<Secret>)>> = BTreeMap::new();
    for declared in &unit.declared {
        let SecretSource::Host(source @ HostSource::AwsProfile { profile, .. }) = &declared.source
        else {
            continue;
        };
        if declared.read().is_some_and(|read| granted.contains(&read)) {
            let fresh = reader.read(source, deadline).ok();
            let variables = profiles.entry(profile).or_default();
            variables.push((declared.name.as_str(), fresh));
        }
    }
    for variables in profiles.into_values() {
        let same = variables.iter().all(|(variable, fresh)| {
            fresh.is_some() == values.iter().any(|(name, _)| name == variable)
        });
        if !same {
            continue;
        }
        for (variable, fresh) in variables {
            let held = values.iter_mut().find(|(name, _)| name == variable);
            if let (Some((_, value)), Some(fresh)) = (held, fresh) {
                *value = fresh;
            }
        }
    }
}
