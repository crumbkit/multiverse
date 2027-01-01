//! What `origin` said about its branches during a fetch.

use std::collections::HashMap;

use crate::folded::folded;

/// The commits of the branches and tags that a fetch of `origin` asked for, as
/// `origin` has them, or nothing when the version-control system made no such
/// report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OriginReport {
    /// The commit of each reference, by the name of its copy in the repository,
    /// such as `refs/remotes/origin/main`.
    commits: Option<HashMap<String, String>>,
}

/// What an [`OriginReport`] says about one branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportedBranch<'a> {
    /// The branch is at this commit.
    At(&'a str),
    /// The report does not name the branch, and names one that differs from it
    /// only in letter case or in its Unicode form.
    OnlyAlike,
    /// The report does not name the branch.
    Absent,
    /// There is no report, so the repository's own copy has to do.
    Unreported,
}

impl OriginReport {
    /// Returns the report that holds `commits`, by the name of each copy.
    #[must_use]
    pub const fn new(commits: Option<HashMap<String, String>>) -> Self {
        Self { commits }
    }

    /// Returns what the report says about the branch whose copy is `reference`,
    /// such as `refs/remotes/origin/main`.
    #[must_use]
    pub fn branch(&self, reference: &str) -> ReportedBranch<'_> {
        let Some(commits) = &self.commits else {
            return ReportedBranch::Unreported;
        };
        if let Some(commit) = commits.get(reference) {
            return ReportedBranch::At(commit);
        }
        let form = folded(reference);
        if commits.keys().any(|name| folded(name) == form) {
            ReportedBranch::OnlyAlike
        } else {
            ReportedBranch::Absent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OriginReport, ReportedBranch};

    #[test]
    fn a_report_tells_another_spelling_of_a_branch_from_an_absent_branch() {
        for (reported, asked, spelled) in [
            ("Fix", "fix", true),
            ("stra\u{df}e", "strasse", true),
            ("\u{3b1}\u{3c2}", "\u{3b1}\u{3c3}", true),
            ("caf\u{e9}", "cafe\u{301}", true),
            ("fix", "fix-2", false),
        ] {
            let commits = [(reported.to_owned(), "A".to_owned())].into();
            let report = OriginReport::new(Some(commits));
            assert_eq!(report.branch(reported), ReportedBranch::At("A"));
            let expected = if spelled {
                ReportedBranch::OnlyAlike
            } else {
                ReportedBranch::Absent
            };
            assert_eq!(report.branch(asked), expected, "{reported} {asked}");
        }
    }
}
