//! The tests of the branch names that mxv takes.

use super::{BadBranchName, BranchName, MOST_BRANCH_BYTES};

fn refused(text: &str) -> BadBranchName {
    text.parse::<BranchName>().unwrap_err()
}

#[test]
fn a_name_that_people_and_bots_give_a_branch_is_taken() {
    for text in [
        "login",
        "fix/login",
        "dependabot/npm_and_yarn/@types/node-1.2",
        "renovate/c++-17.x",
        "issue#12",
        "a=b",
        "v1.2_rc",
        "ahead",
        "HEAD-1",
        "fix/head",
        &"b".repeat(MOST_BRANCH_BYTES),
    ] {
        let name: BranchName = text.parse().unwrap();
        assert_eq!(name.as_str(), text);
        assert_eq!(name.to_string(), text);
    }
}

#[test]
fn a_name_with_a_character_that_a_shell_or_markdown_reads_is_refused() {
    for text in [
        "a`id`",
        "a'b",
        "a\"b",
        "a b",
        "a\nb",
        "a$(id)",
        "a;id",
        "a|id",
        "a&id",
        "a<b",
        "a~1",
        "a^",
        "a:b",
        "a?",
        "a*",
        "a[b]",
        "a\\b",
        "a@{1}",
        "a!b",
        "a%b",
        "a,b",
        "é",
        "a\u{202e}b",
        "a\u{fffd}b",
        "a\u{1b}[31m",
    ] {
        assert_eq!(refused(text), BadBranchName::Character, "{text:?}");
    }
}

#[test]
fn a_name_that_breaks_a_rule_of_git_is_refused_with_that_rule() {
    for (text, rule) in [
        ("", BadBranchName::Empty),
        ("-f", BadBranchName::Dash),
        ("--upload-pack=x", BadBranchName::Dash),
        ("HEAD", BadBranchName::Reserved),
        ("head", BadBranchName::Reserved),
        ("Head", BadBranchName::Reserved),
        ("hEaD", BadBranchName::Reserved),
        ("@", BadBranchName::Reserved),
        ("a..b", BadBranchName::Dots),
        ("a.", BadBranchName::Dots),
        ("/a", BadBranchName::Slashes),
        ("a/", BadBranchName::Slashes),
        ("a//b", BadBranchName::Slashes),
        (".a", BadBranchName::Part),
        ("a/.b", BadBranchName::Part),
        ("a.lock", BadBranchName::Part),
        ("a.lock/b", BadBranchName::Part),
    ] {
        assert_eq!(refused(text), rule, "{text:?}");
    }
    assert_eq!(
        refused(&"b".repeat(MOST_BRANCH_BYTES + 1)),
        BadBranchName::TooLong
    );
}

/// git takes every name that mxv takes, so no name fails only once git
/// creates the branch.
#[test]
fn git_takes_each_name_that_mxv_takes() {
    let dir = tempfile::tempdir().unwrap();
    for text in ["fix/login", "a@b/#1=2+c", "x-", "_", "=a", "#1", "+", "a@"] {
        let name: BranchName = text.parse().unwrap();
        let printed = crate::testing::git(dir.path(), &["check-ref-format", "--branch", text]);
        assert_eq!(printed.trim(), name.as_str());
    }
}
