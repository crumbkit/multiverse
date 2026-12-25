//! The failure of a task whose approval is gone after mxv read its values.

use phase::SecretRead;

use super::declared::{Declared, Fallback};
use super::{AskedSecret, SecretFailure, SecretProblem, SecretSource, UnitSecrets};
use crate::manifest::Manifest;

impl UnitSecrets {
    /// Returns the failure `problem` of the first required variable of `reads`,
    /// or else of the first one, for a task whose values must not reach it any
    /// more. `missing` are the secrets whose approval is gone. It always returns
    /// one, also for a read that the unit does not declare, so that no caller can
    /// take a mismatch for an approval.
    pub(crate) fn withdrawn(
        &self,
        reads: &[SecretRead],
        missing: Vec<AskedSecret>,
        problem: SecretProblem,
    ) -> SecretFailure {
        let read = |declared: &&Declared| {
            let name = declared.name.as_str();
            reads.iter().any(|read| read.variable() == name)
        };
        let mut found = self.declared.iter().filter(read).collect::<Vec<_>>();
        found.sort_by_key(|declared| !matches!(declared.fallback, Fallback::Required));
        if let Some(declared) = found.first() {
            // The sign-in of a store repairs no approval, so none is named.
            return SecretFailure {
                missing,
                ..self.failure(declared, problem, &Manifest::default())
            };
        }
        let first = reads.first();
        let text = |part: fn(&SecretRead) -> &str| first.map_or("", part).to_owned();
        SecretFailure {
            consumer: self.consumer.clone(),
            variable: text(SecretRead::variable),
            source: SecretSource::Reference {
                store: text(SecretRead::store),
                reference: text(SecretRead::reference),
            },
            file: self.source.clone(),
            problem,
            sign_in_table: None,
            keychain: None,
            missing,
        }
    }
}
