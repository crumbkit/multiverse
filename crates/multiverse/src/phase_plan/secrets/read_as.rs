//! What a unit's secrets were read for, so that mxv notices before the start
//! when the unit's starmap file or its approvals changed since the read.

use std::collections::BTreeMap;

use phase::SecretRead;
use starmap::Secret;

use super::declared::Fallback;
use super::{SecretSource, UnitSecrets};
use crate::manifest::HostSource;

/// What a unit declared and what a person had granted when its secrets were
/// read. It holds no value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadAs {
    /// Each secret or generated variable, where its value comes from, and
    /// whether the unit needs it.
    declared: BTreeMap<String, (SecretSource, bool)>,
    /// The reads of the unit that a person had granted.
    granted: Vec<SecretRead>,
}

impl ReadAs {
    /// Returns what `unit` declares, of which `granted` is granted.
    pub(crate) fn of(unit: &UnitSecrets, granted: &[SecretRead]) -> Self {
        let declared = unit.declared.iter().map(|declared| {
            let required = matches!(declared.fallback, Fallback::Required);
            let name = declared.name.as_str().to_owned();
            (name, (declared.source.clone(), required))
        });
        Self {
            declared: declared.collect(),
            granted: granted.to_vec(),
        }
    }

    /// Reports whether values that were read for this may go to a unit that is
    /// `now`: it declares the same, and no approval is gone.
    pub(crate) fn covers(&self, now: &Self) -> bool {
        self.declared == now.declared && self.granted.iter().all(|read| now.granted.contains(read))
    }

    /// Returns those of `values`, which were read for this, that still hold for
    /// a unit that is `now`: the variable has the same source, and its approval
    /// was there and still is. The credentials of an AWS profile belong
    /// together and expire, so none of them is among the result.
    pub(crate) fn still_held(&self, now: &Self, values: &[(String, Secret)]) -> Held {
        let granted = |variable: &str| {
            let read = |granted: &[SecretRead]| {
                granted
                    .iter()
                    .find(|read| read.variable() == variable)
                    .cloned()
            };
            read(&self.granted) == read(&now.granted)
        };
        let holds = |variable: &str| {
            let (Some((before, _)), Some((source, _))) =
                (self.declared.get(variable), now.declared.get(variable))
            else {
                return false;
            };
            let expires = matches!(source, SecretSource::Host(HostSource::AwsProfile { .. }));
            before == source && !expires && granted(variable)
        };
        values
            .iter()
            .filter(|(variable, _)| holds(variable))
            .map(|(variable, value)| (variable.clone(), value.duplicate()))
            .collect()
    }
}

/// The values of a unit that need no second read, by variable.
pub(crate) type Held = BTreeMap<String, Secret>;

/// What a unit may read, and what mxv holds of it already.
#[derive(Debug, Default)]
pub(crate) struct Allowed {
    /// The reads of the unit that a person granted.
    pub(crate) granted: Vec<SecretRead>,
    /// The values that an earlier read of the command gave and that still hold.
    pub(crate) held: Held,
}

impl Allowed {
    /// Returns the granted reads whose value mxv does not hold.
    pub(super) fn to_read(&self) -> Vec<SecretRead> {
        let missing = |read: &&SecretRead| !self.held.contains_key(read.variable());
        self.granted.iter().filter(missing).cloned().collect()
    }
}
