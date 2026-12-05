use std::path::{Path, PathBuf};

use multiverse::{Approvals, Manifest};

use crumbkit::Recovery;

use super::{APPROVAL_WARNING, Checkable, approval_failure, approval_prompt, ask_and_approve};
use crate::processes;

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

#[test]
fn the_approval_prompt_warns_that_a_check_prints_its_credential_and_must_not_be_run_by_hand() {
    let words = words("op read op://acme-vault/acme-item/credential");

    let prompt = approval_prompt(&[], [("acme", words.as_slice(), "op signin")]);

    assert!(prompt.contains(APPROVAL_WARNING), "{prompt}");
    assert!(prompt.contains("do not run one by hand"), "{prompt}");
    let warning = prompt.find(APPROVAL_WARNING).unwrap();
    let question = prompt.find("[y/N]").unwrap();
    assert!(warning < question, "{prompt}");
}

#[test]
fn the_approval_prompt_shows_each_check_and_its_sign_in_before_the_question() {
    let words = words("aws sts get-caller-identity --profile work");

    let prompt = approval_prompt(
        &[],
        [("aws", words.as_slice(), "aws sso login --profile work")],
    );

    assert_eq!(
        prompt,
        concat!(
            "The manifest declares these secrets. mxv runs each check command on this machine, and prints its sign_in when the check fails:\n",
            "  aws\n",
            "    check: [\"aws\", \"sts\", \"get-caller-identity\", \"--profile\", \"work\"]\n",
            "    sign_in: \"aws sso login --profile work\"\n",
            "A check command can print the credential it uses, such as `op read` does. mxv discards what a check prints, so do not run one by hand.\n",
            "mxv prints a sign_in for you or an agent to run. Approve it only if it signs in and prints no secret.\n",
            "A yes withdraws any other check or sign_in approved earlier for these secrets in these repositories, such as one another branch declares.\n",
            "Run these checks now and in any workspace of these repositories that declares the same secret with the same check and sign_in, and print their sign_in when a check fails? [y/N] ",
        )
    );
}

#[test]
fn the_approval_prompt_says_first_why_it_asks_again_for_a_check_with_an_old_approval() {
    let words = words("true");

    let prompt = approval_prompt(&["aws"], [("aws", words.as_slice(), "aws sso login")]);

    assert!(
        prompt.starts_with(
            "mxv asks again for aws, because an approval now covers the sign_in as well as the check.\nThe manifest declares these secrets."
        ),
        "{prompt}"
    );
}

#[test]
fn the_approval_prompt_gives_no_reason_when_no_check_had_an_old_approval() {
    let words = words("true");

    let prompt = approval_prompt(&[], [("aws", words.as_slice(), "aws sso login")]);

    assert!(prompt.starts_with("The manifest declares"), "{prompt}");
    assert!(!prompt.contains("asks again"), "{prompt}");
}

/// Returns the secrets that the manifest `text` declares, as a workspace
/// lists them.
fn checkables(text: &str) -> Vec<Checkable> {
    Manifest::parse(text, Path::new("/repo/mxv.toml"))
        .unwrap()
        .secrets
        .into_iter()
        .map(|(name, secret)| (name, secret, PathBuf::from(".")))
        .collect()
}

/// Answers `text` with `reply` through the same function a person's
/// answer passes, and returns the prompt that was shown.
fn reply(text: &str, reply: &str, shown: &mut String) -> bool {
    let mut prompt = Vec::new();
    let yes = processes::answer(text, &mut prompt, &mut reply.as_bytes());
    *shown = String::from_utf8(prompt).unwrap();
    yes
}

fn covered(approvals: &Approvals, list: &[Checkable], index: usize) -> bool {
    approvals.covers(&list[index].0, &list[index].1)
}

/// The manifest of two secrets that share the check `false`.
const SHARED_CHECK: &str = concat!(
    "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws login\"\n",
    "[secrets.op]\ncheck = [\"false\"]\nsign_in = \"op signin\"\n",
);

#[test]
fn a_yes_at_the_prompt_approves_the_listed_secret_and_keeps_another_secret_of_the_same_check() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = checkables(SHARED_CHECK);
    approvals
        .approve(&[(list[0].0.as_str(), &list[0].1)])
        .unwrap();
    let mut shown = String::new();

    ask_and_approve(&approvals, &list, |text| reply(text, "y\n", &mut shown)).unwrap();

    assert!(shown.contains("  op\n"), "{shown}");
    assert!(!shown.contains("  aws\n"), "{shown}");
    assert!(covered(&approvals, &list, 0));
    assert!(covered(&approvals, &list, 1));
}

#[test]
fn a_no_at_the_prompt_approves_nothing_and_keeps_the_earlier_approvals() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = checkables(SHARED_CHECK);
    approvals
        .approve(&[(list[0].0.as_str(), &list[0].1)])
        .unwrap();
    let mut shown = String::new();

    ask_and_approve(&approvals, &list, |text| reply(text, "n\n", &mut shown)).unwrap();

    assert!(shown.contains("  op\n"), "{shown}");
    assert!(covered(&approvals, &list, 0));
    assert!(!covered(&approvals, &list, 1));
}

/// The manifest of one workspace: `a` was approved earlier with the
/// `sign_in` `a first`, and `b` is new.
const FIRST: &str = concat!(
    "[secrets.a]\ncheck = [\"true\"]\nsign_in = \"a first\"\n",
    "[secrets.b]\ncheck = [\"true\", \"-v\"]\nsign_in = \"b login\"\n",
);

/// The manifest of another workspace of the same repositories, whose `a`
/// has another `sign_in`.
const REPLACED: &str = "[secrets.a]\ncheck = [\"true\"]\nsign_in = \"a replaced\"\n";

#[test]
fn a_yes_keeps_a_replacement_that_another_workspace_approved_while_the_prompt_waited() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let first = checkables(FIRST);
    let replaced = checkables(REPLACED);
    approvals
        .approve(&[(first[0].0.as_str(), &first[0].1)])
        .unwrap();
    let other = Approvals::in_state(state.path(), "/repo");
    let mut shown = String::new();

    ask_and_approve(&approvals, &first, |text| {
        // A person answers yes in the other workspace while this prompt
        // waits.
        other
            .approve(&[(replaced[0].0.as_str(), &replaced[0].1)])
            .unwrap();
        reply(text, "y\n", &mut shown)
    })
    .unwrap();

    assert!(!shown.contains("a first"), "{shown}");
    assert!(covered(&approvals, &replaced, 0));
    assert!(!covered(&approvals, &first, 0));
    assert!(covered(&approvals, &first, 1));
}

#[test]
fn a_yes_with_no_other_yes_meanwhile_keeps_the_earlier_approval_and_adds_the_new_one() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let first = checkables(FIRST);
    approvals
        .approve(&[(first[0].0.as_str(), &first[0].1)])
        .unwrap();
    let mut shown = String::new();

    ask_and_approve(&approvals, &first, |text| reply(text, "y\n", &mut shown)).unwrap();

    assert!(covered(&approvals, &first, 0));
    assert!(covered(&approvals, &first, 1));
}

#[test]
fn a_yes_that_meets_the_held_approvals_lock_says_to_run_mxv_preflight_again() {
    let error = approval_failure(multiverse::Error::Busy {
        path: PathBuf::from("/state/mxv/preflight-approved.lock"),
    });
    let failure = error.failure();

    assert_eq!(failure.code().as_str(), "mxv::workspace::busy");
    assert_eq!(
        failure.to_string(),
        "another `mxv preflight` holds the lock /state/mxv/preflight-approved.lock on the file of approved checks, so mxv recorded no approval"
    );
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{error:?} offers no hint");
    };
    assert_eq!(
        hint,
        "another `mxv preflight` answer, possibly in another workspace, is writing approvals; run `mxv preflight` again and answer the question again"
    );
    assert!(!hint.contains("mxv up"), "{hint}");
}

#[test]
fn a_yes_that_cannot_write_the_approvals_keeps_the_library_failure_and_its_recovery() {
    let error = approval_failure(multiverse::Error::Unwritable {
        path: PathBuf::from("/state/mxv/preflight-approved"),
        source: std::io::Error::other("disk full"),
    });
    let failure = error.failure();

    assert_eq!(failure.code().as_str(), "mxv::file::unwritable");
    assert!(!failure.to_string().contains("mxv preflight"), "{error:?}");
}
