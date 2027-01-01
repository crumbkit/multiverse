//! The tests of the merge verdict with the commits that origin reports during
//! its fetch.

use std::path::Path;

use super::Verdict;
use super::tests::{Setup, commit, created, kept, merge_by_fast_forward, setup, verdict};
use crate::record::Workspace;
use crate::testing::{git, write};

/// A workspace whose branch has a commit of its own that origin holds under the
/// branch's name, and the origin's commits.
struct Published {
    setup: Setup,
    workspace: Workspace,
    /// The commit that the branch started from.
    start: String,
    /// The commit of the branch.
    own: String,
    /// A commit that origin's main branch got since.
    later: String,
}

impl Published {
    fn new() -> Self {
        let setup = setup();
        let workspace = created(&setup);
        let checkout = &workspace.checkouts[0].path;
        let head = || git(checkout, &["rev-parse", "HEAD"]).trim().to_owned();
        let start = head();
        git(checkout, &["checkout", "--quiet", "-b", "later"]);
        commit(checkout, "later.md", "later");
        let later = head();
        git(checkout, &["push", "--quiet", "origin", "later"]);
        git(checkout, &["checkout", "--quiet", "reading-list"]);
        commit(checkout, "notes.md", "draft");
        let own = head();
        git(checkout, &["push", "--quiet", "origin", "reading-list"]);
        Self {
            setup,
            workspace,
            start,
            own,
            later,
        }
    }

    fn checkout(&self) -> &Path {
        &self.workspace.checkouts[0].path
    }

    /// Makes `held` the branches of origin, in its one file of packed
    /// references.
    fn origin_holds(&self, held: &[(&str, &str)]) {
        let origin = &self.setup.fixture.origin;
        git(origin, &["pack-refs", "--all"]);
        let mut held: Vec<String> = held
            .iter()
            .map(|(name, commit)| format!("{commit} refs/heads/{name}\n"))
            .collect();
        held.sort_unstable_by_key(|line| line.split_once(' ').map(|(_, name)| name.to_owned()));
        write(origin.join("packed-refs"), held.concat());
    }

    fn verdict(&self) -> Verdict {
        verdict(&self.setup, &self.workspace, false)
    }
}

#[test]
fn the_commit_that_origin_reports_for_main_decides_the_verdict() {
    for (moved, packed) in [(false, false), (false, true), (true, false), (true, true)] {
        let published = Published::new();
        let Published {
            start, own, later, ..
        } = &published;
        let main = if moved { later } else { start };
        published.origin_holds(&[("main", main), ("reading-list", own)]);
        git(published.checkout(), &["fetch", "--quiet", "origin"]);
        if packed {
            git(published.checkout(), &["pack-refs", "--all"]);
        }
        published.origin_holds(&[("Main", own), ("main", main), ("reading-list", own)]);
        let verdict = published.verdict();
        let reason = kept(&verdict);
        assert!(
            reason.contains("is not merged"),
            "{moved} {packed}: {reason}"
        );
    }
}

#[test]
fn a_branch_that_main_holds_is_merged_beside_a_branch_with_a_similar_name() {
    let published = Published::new();
    let Published { start, own, .. } = &published;
    // The checkout fetches `main` first, in a fetch of its own.
    published.origin_holds(&[("main", own), ("reading-list", own)]);
    git(published.checkout(), &["fetch", "--quiet", "origin"]);
    published.origin_holds(&[("Main", start), ("main", own), ("reading-list", own)]);
    assert_eq!(published.verdict(), Verdict::Merged);
}

#[test]
fn a_branch_that_origin_reports_only_in_another_spelling_is_kept() {
    let published = Published::new();
    let own = &published.own;
    published.origin_holds(&[("Reading-List", own), ("main", own)]);
    git(
        published.checkout(),
        &["update-ref", "-d", "refs/remotes/origin/reading-list"],
    );
    let verdict = published.verdict();
    assert!(kept(&verdict).contains("is not merged"));
}

#[test]
fn a_merged_branch_that_origin_deleted_is_merged() {
    let published = Published::new();
    merge_by_fast_forward(published.checkout());
    // The person's own config can make each fetch prune.
    git(published.checkout(), &["config", "fetch.prune", "false"]);
    published.origin_holds(&[("main", &published.own)]);
    assert_eq!(published.verdict(), Verdict::Merged);
}

#[test]
fn a_workspace_whose_start_branch_origin_no_longer_has_is_kept() {
    let published = Published::new();
    let own = &published.own;
    merge_by_fast_forward(published.checkout());
    published.origin_holds(&[("reading-list", own), ("trunk", own)]);
    let verdict = published.verdict();
    let reason = kept(&verdict);
    assert!(
        reason.contains("did not name the branch \"main\""),
        "{reason}"
    );
}
