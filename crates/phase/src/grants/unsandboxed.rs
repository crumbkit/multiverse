//! The apps of a growth that would run outside the sandbox, which a question
//! repeats after its list, and the checkout that declares each app.

use super::{Asked, Grant, GrantPlace, Growth};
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

    /// Returns the checkout of `app`, or `None` when its request named none or
    /// this growth does not hold it.
    #[must_use]
    pub fn place(&self, app: &AppName) -> Option<&GrantPlace> {
        self.places.get(app)
    }

    /// Returns how many apps would run outside the sandbox if this growth
    /// were granted.
    #[must_use]
    pub fn unsandboxed(&self) -> usize {
        self.unsandboxed_apps().count()
    }
}
