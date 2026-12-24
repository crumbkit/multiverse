//! The apps of a growth that would run outside the sandbox, which a question
//! repeats after its list.

use super::{Asked, Grant, Growth};
use crate::name::AppName;

impl Growth {
    /// Returns the apps that would run outside the sandbox if this growth
    /// were granted, in name order.
    pub fn unsandboxed_apps(&self) -> impl Iterator<Item = &AppName> {
        self.apps
            .iter()
            .filter(|(_, asked)| {
                matches!(asked, Asked::New(Grant::Unsandboxed) | Asked::Unsandboxed)
            })
            .map(|(app, _)| app)
    }

    /// Returns how many apps would run outside the sandbox if this growth
    /// were granted.
    #[must_use]
    pub fn unsandboxed(&self) -> usize {
        self.unsandboxed_apps().count()
    }
}
