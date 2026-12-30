//! The tests of the listing of an origin's references.

use std::num::NonZeroU64;
use std::path::Path;
use std::time::Duration;

use super::{listed_within, origin_heads, read};
use crate::backend::OriginHeads;
use crate::error::Error;
use crate::git::FETCH_DEADLINE;
use crate::repo_url::{GitRemote, RepoUrl};
use crate::testing::{Fixture, fixture, git, open_pull_request, push_branch};

fn url(fixture: &Fixture) -> GitRemote {
    RepoUrl::from_remote(&fixture.origin.display().to_string()).unwrap()
}

fn seven() -> NonZeroU64 {
    NonZeroU64::new(7).unwrap()
}

fn listed(fixture: &Fixture, number: Option<NonZeroU64>) -> OriginHeads {
    origin_heads(
        Path::new("/nowhere/app.git"),
        &url(fixture),
        number,
        FETCH_DEADLINE,
    )
    .unwrap()
}

#[test]
fn one_listing_gives_the_default_branch_the_branches_and_the_head_of_the_pull_request() {
    let fixture = fixture();
    let main = git(&fixture.origin, &["rev-parse", "main"]);
    let login = push_branch(&fixture, "fix/login");
    open_pull_request(&fixture, 7, &login);
    open_pull_request(&fixture, 17, main.trim());
    let heads = listed(&fixture, Some(seven()));
    assert_eq!(heads.default.as_deref(), Some("main"));
    assert_eq!(
        heads.branches,
        [
            ("fix/login".to_owned(), login.clone()),
            ("main".to_owned(), main.trim().to_owned()),
        ]
    );
    assert_eq!(heads.pull_request, Some(login));
}

#[test]
fn a_pull_request_that_the_origin_does_not_list_has_no_head() {
    let fixture = fixture();
    assert_eq!(listed(&fixture, Some(seven())).pull_request, None);
    assert_eq!(listed(&fixture, None).pull_request, None);
}

#[test]
fn a_reference_that_only_ends_like_a_branch_or_a_pull_request_is_left_out() {
    let fixture = fixture();
    let login = push_branch(&fixture, "login");
    for reference in [
        "refs/x/refs/heads/y",
        "refs/x/refs/pull/7/head",
        "refs/x/HEAD",
        "refs/tags/v1",
    ] {
        git(&fixture.origin, &["update-ref", reference, &login]);
    }
    let heads = listed(&fixture, Some(seven()));
    let names: Vec<&str> = heads
        .branches
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["login", "main"]);
    assert_eq!(heads.tags, [("v1".to_owned(), login)]);
    assert_eq!(heads.pull_request, None);
    assert_eq!(heads.default.as_deref(), Some("main"));
}

#[test]
fn an_annotated_tag_is_listed_once_with_its_tag_object() {
    let fixture = fixture();
    git(&fixture.origin, &["tag", "-a", "-m", "One", "v1", "main"]);
    let object = git(&fixture.origin, &["rev-parse", "refs/tags/v1"]);
    let tags = listed(&fixture, None).tags;
    assert_eq!(tags, [("v1".to_owned(), object.trim().to_owned())]);
}

#[test]
fn a_listing_that_reaches_the_most_bytes_that_mxv_reads_fails() {
    let fixture = fixture();
    let mirror = Path::new("/nowhere/app.git");
    let error =
        listed_within(mirror, &url(&fixture), Some(seven()), (FETCH_DEADLINE, 64)).unwrap_err();
    let Error::MirrorFetchFailed { message, .. } = &error else {
        panic!("{error:?}");
    };
    assert!(message.contains("64 bytes"), "{message}");
}

#[test]
fn a_listing_that_misses_its_deadline_fails_as_timed_out() {
    let fixture = fixture();
    let mirror = Path::new("/nowhere/app.git");
    let error = origin_heads(mirror, &url(&fixture), None, Duration::ZERO).unwrap_err();
    assert!(matches!(error, Error::TimedOut { .. }), "{error:?}");
}

#[test]
fn an_origin_that_git_cannot_read_fails_as_a_fetch_does() {
    let url = RepoUrl::from_remote("/nowhere/origin.git").unwrap();
    let error =
        origin_heads(Path::new("/nowhere/app.git"), &url, None, FETCH_DEADLINE).unwrap_err();
    assert!(
        matches!(error, Error::MirrorFetchFailed { .. }),
        "{error:?}"
    );
}

#[test]
fn a_line_without_a_tab_and_a_head_that_names_no_branch_are_read_as_nothing() {
    let heads = read(
        "warning\nref: refs/x/y\tHEAD\nref: refs/heads/\tHEAD\n",
        None,
    );
    assert_eq!(heads, OriginHeads::default());
}

#[test]
fn the_default_branch_of_an_origin_is_the_one_that_its_head_names() {
    let fixture = fixture();
    push_branch(&fixture, "trunk");
    git(
        &fixture.origin,
        &["symbolic-ref", "HEAD", "refs/heads/trunk"],
    );
    assert_eq!(listed(&fixture, None).default.as_deref(), Some("trunk"));
}
