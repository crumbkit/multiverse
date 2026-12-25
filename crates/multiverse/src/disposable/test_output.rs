//! The directories of browser-test output, which only an archive deletes for
//! their name, and only when its caller asks for that.

use super::{DisposableSet, DisposableSource, PathGlob};

/// The names of the directories of browser-test output. Playwright writes
/// each of them by default and empties it before its next run writes there.
/// A trace in one can hold a session token.
///
/// The names are not in [`DISPOSABLE`](crate::DISPOSABLE), so `clean`,
/// `reclaim` and `remove` never delete such a directory for its name. An
/// archive whose options hold
/// [`TestOutput::Delete`](crate::TestOutput::Delete) deletes one when git
/// ignores it as a whole and it holds no tracked file and no repository, and
/// a restore does not bring it back.
pub const TEST_OUTPUT: &[&str] = &["test-results", "playwright-report", "blob-report"];

impl DisposableSet {
    /// Returns the set of the [`TEST_OUTPUT`] directories alone, each as a
    /// glob such as `test-results/` that matches the directory at any depth.
    #[must_use]
    pub fn test_output() -> Self {
        Self {
            globs: TEST_OUTPUT
                .iter()
                .filter_map(|name| PathGlob::parse(&format!("{name}/")).ok())
                .map(|glob| (glob, DisposableSource::BuiltIn))
                .collect(),
        }
    }

    /// Returns this set with each glob of `other` added, from the same
    /// source.
    #[must_use]
    pub(crate) fn and(mut self, other: Self) -> Self {
        self.globs.extend(other.globs);
        self
    }
}
