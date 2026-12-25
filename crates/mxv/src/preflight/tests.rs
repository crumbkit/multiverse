use crate::question::ending::Screen;
use std::path::{Path, PathBuf};

use multiverse::{Approvals, Checked, Manifest, Outcome, Preflight};

use crumbkit::{Call, Recovery, Then};

use super::approval::{APPROVAL_WARNING, approval_failure, approval_prompt, ask_and_approve};
use super::{Checkable, PreflightResult};
use crate::testing::Answers;

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

/// Returns what the question `text` shows a person at a terminal.
fn shown(text: &str) -> String {
    let mut person = Answers::new("n\n");
    person.ask(text);
    person.shown()
}

#[test]
fn the_approval_prompt_warns_that_a_check_prints_its_credential_and_must_not_be_run_by_hand() {
    let words = words("op read op://acme-vault/acme-item/credential");

    let prompt = shown(&approval_prompt(
        Screen::TESTED,
        &[],
        [("acme", words.as_slice(), "op signin")],
    ));

    assert!(prompt.contains(APPROVAL_WARNING), "{prompt}");
    assert!(prompt.contains("do not run one by hand"), "{prompt}");
    let warning = prompt.find(APPROVAL_WARNING).unwrap();
    let question = prompt.find("[y/N]").unwrap();
    assert!(warning < question, "{prompt}");
}

#[test]
fn the_approval_prompt_shows_each_check_and_its_sign_in_before_the_question() {
    let words = words("aws sts get-caller-identity --profile work");

    let prompt = shown(&approval_prompt(
        Screen::TESTED,
        &[],
        [("aws", words.as_slice(), "aws sso login --profile work")],
    ));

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
            "In short:\n",
            "  aws: \"aws sts get-caller-identity --profile work\"\n",
            "A yes runs 1 check outside the sandbox, with everything your account can reach.\n",
            "Run these checks now and in any workspace of these repositories that declares the same secret with the same check and sign_in, and print their sign_in when a check fails? [y/N] ",
        )
    );
}

#[test]
fn the_approval_prompt_says_first_why_it_asks_again_for_a_check_with_an_old_approval() {
    let words = words("true");

    let prompt = approval_prompt(
        Screen::TESTED,
        &["aws"],
        [("aws", words.as_slice(), "aws sso login")],
    );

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

    let prompt = approval_prompt(
        Screen::TESTED,
        &[],
        [("aws", words.as_slice(), "aws sso login")],
    );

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

/// Answers `text` with `reply` through the same question a person's
/// answer passes, and returns the prompt that was shown.
fn reply(text: &str, reply: &str, shown: &mut String) -> bool {
    let mut person = Answers::new(reply);
    let yes = person.ask(text);
    *shown = person.shown();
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

    ask_and_approve(&approvals, Screen::TESTED, "shop", &list, |text| {
        reply(text, "y\n", &mut shown)
    })
    .unwrap();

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

    ask_and_approve(&approvals, Screen::TESTED, "shop", &list, |text| {
        reply(text, "n\n", &mut shown)
    })
    .unwrap();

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

    ask_and_approve(&approvals, Screen::TESTED, "shop", &first, |text| {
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

    ask_and_approve(&approvals, Screen::TESTED, "shop", &first, |text| {
        reply(text, "y\n", &mut shown)
    })
    .unwrap();

    assert!(covered(&approvals, &first, 0));
    assert!(covered(&approvals, &first, 1));
}

#[test]
fn a_yes_that_meets_the_held_approvals_lock_is_answered_again_by_a_person_for_that_workspace() {
    let error = approval_failure(
        multiverse::Error::Busy {
            path: PathBuf::from("/state/mxv/preflight-approved.lock"),
        },
        "shop",
    );
    let failure = error.failure();

    assert_eq!(failure.code().as_str(), "mxv::workspace::busy");
    assert_eq!(
        failure.to_string(),
        "another `mxv preflight` holds the lock \"/state/mxv/preflight-approved.lock\" on the file of approved checks, so mxv recorded no approval"
    );
    let Recovery::After {
        repair,
        then: Then::Terminal(call),
    } = failure.recovery()
    else {
        panic!("{error:?} leaves a person no step");
    };
    assert_eq!(call, Call::new(&["preflight"]).value("workspace", "shop"));
    assert!(
        repair.contains("approve each check and each sign_in that the workspace shop declares"),
        "{repair}"
    );
}

#[test]
fn a_yes_that_cannot_write_the_approvals_keeps_the_library_failure_and_its_recovery() {
    let error = approval_failure(
        multiverse::Error::Unwritable {
            path: PathBuf::from("/state/mxv/preflight-approved"),
            source: std::io::Error::other("disk full"),
        },
        "shop",
    );
    let failure = error.failure();

    assert_eq!(failure.code().as_str(), "mxv::file::unwritable");
    assert!(!failure.to_string().contains("mxv preflight"), "{error:?}");
}

/// Returns the row of the source table `name` whose check showed
/// `outcome`.
fn source_row(name: &str, source: multiverse::HostSource, outcome: Outcome) -> Checked {
    Checked {
        name: name.to_owned(),
        outcome,
        sign_in: (outcome != Outcome::Works)
            .then(|| source.sign_in())
            .flatten(),
        source: Some(source),
        checkout: None,
        file: Some(PathBuf::from("/work/shop/mxv.toml")),
    }
}

/// The sources of the preflight mockup: a GitHub login, two variables of
/// one AWS profile, and an npm token from the environment.
fn mockup_sources(github: Outcome) -> Preflight {
    let aws = |field| multiverse::HostSource::AwsProfile {
        profile: "deploy".to_owned(),
        field,
    };
    Preflight {
        checked: vec![
            source_row(
                "AWS_ACCESS_KEY_ID",
                aws(multiverse::AwsField::AccessKeyId),
                Outcome::Failed,
            ),
            source_row(
                "AWS_SECRET_ACCESS_KEY",
                aws(multiverse::AwsField::SecretAccessKey),
                Outcome::Failed,
            ),
            source_row(
                "GH_TOKEN",
                multiverse::HostSource::GithubLogin {
                    host: "github.com".to_owned(),
                },
                github,
            ),
            source_row(
                "NPM_TOKEN",
                multiverse::HostSource::Env {
                    variable: "NPM_TOKEN".to_owned(),
                },
                Outcome::Failed,
            ),
        ],
    }
}

#[test]
fn the_report_of_source_tables_names_mxvs_own_sign_in_and_check_as_the_mockup_shows() {
    let report = PreflightResult::from(("shop", &mockup_sources(Outcome::Works)));

    assert_eq!(
        report.to_string(),
        "AWS_ACCESS_KEY_ID: sign in with `aws sso login --profile deploy` (the check \"aws sts get-caller-identity --profile deploy\" failed)\n\
         AWS_SECRET_ACCESS_KEY: sign in with `aws sso login --profile deploy` (the check \"aws sts get-caller-identity --profile deploy\" failed)\n\
         GH_TOKEN: works\n\
         NPM_TOKEN: set NPM_TOKEN in the environment you run mxv in (it is not set)\n\
         2 sign-ins are needed before work starts. Run `aws sso login --profile deploy` and set NPM_TOKEN, then run `mxv preflight` to check again.\n"
    );
}

#[test]
fn a_source_row_whose_program_is_missing_names_the_install() {
    let report = PreflightResult::from(("shop", &mockup_sources(Outcome::NotFound)));
    let text = report.to_string();

    assert!(
        text.contains("GH_TOKEN: install the GitHub CLI, `gh`, which mxv did not find on PATH\n"),
        "{text}"
    );
}

#[test]
fn the_json_row_of_a_source_table_names_its_source_and_reference() {
    let report = PreflightResult::from(("shop", &mockup_sources(Outcome::Works)));
    let json = serde_json::to_value(&report).unwrap();

    let rows = json["secrets"].as_array().unwrap();
    assert_eq!(rows[0]["source"], "aws-profile");
    assert_eq!(rows[0]["reference"], "deploy");
    assert_eq!(rows[2]["source"], "github-login");
    assert_eq!(rows[2]["reference"], "github.com");
    assert_eq!(rows[3]["source"], "env");
    assert_eq!(rows[3]["reference"], "NPM_TOKEN");
}

#[test]
fn the_json_row_of_a_table_with_a_check_names_no_source() {
    let report = PreflightResult::from((
        "shop",
        &Preflight {
            checked: vec![Checked {
                name: "aws".to_owned(),
                outcome: Outcome::Works,
                sign_in: None,
                source: None,
                checkout: None,
                file: None,
            }],
        },
    ));
    let json = serde_json::to_value(&report).unwrap();

    assert_eq!(json["secrets"][0]["source"], serde_json::Value::Null);
    assert_eq!(json["secrets"][0]["reference"], serde_json::Value::Null);
    assert_eq!(report.to_string(), "aws: works\nEvery sign-in works.\n");
}

#[test]
fn a_source_row_whose_program_cannot_start_names_its_check_and_no_install() {
    let report = PreflightResult::from(("shop", &mockup_sources(Outcome::Unrunnable)));
    let text = report.to_string();

    assert!(
        text.contains("GH_TOKEN: sign in with `gh auth login --hostname github.com` (the check \"gh auth status --hostname github.com\" could not start)\n"),
        "{text}"
    );
    assert!(!text.contains("did not find"), "{text}");
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["secrets"][2]["reason"], "unrunnable");
}

#[test]
fn a_source_row_whose_program_is_missing_has_the_reason_not_found() {
    let report = PreflightResult::from(("shop", &mockup_sources(Outcome::NotFound)));
    let json = serde_json::to_value(&report).unwrap();

    assert_eq!(json["secrets"][2]["reason"], "not_found");
}

/// Returns a GitHub row of the table that the file of `checkout`, or the
/// workspace manifest, names.
fn github_row(host: &str, checkout: Option<&str>) -> Checked {
    let mut row = source_row(
        "GH_TOKEN",
        multiverse::HostSource::GithubLogin {
            host: host.to_owned(),
        },
        Outcome::Works,
    );
    row.checkout = checkout.map(str::to_owned);
    row
}

#[test]
fn two_rows_of_one_name_from_two_files_name_the_checkout_or_the_workspace_manifest() {
    let report = PreflightResult::from((
        "shop",
        &Preflight {
            checked: vec![
                github_row("github.com", None),
                github_row("github.example.com", Some("web")),
            ],
        },
    ));

    assert_eq!(
        report.to_string(),
        "GH_TOKEN (the workspace manifest): works\n\
         GH_TOKEN (the checkout \"web\"): works\n\
         Every sign-in works.\n"
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["secrets"][0]["checkout"], serde_json::Value::Null);
    assert_eq!(json["secrets"][1]["checkout"], "web");
}

#[test]
fn a_row_whose_name_no_other_row_shares_names_no_file_in_its_text() {
    let report = PreflightResult::from((
        "shop",
        &Preflight {
            checked: vec![github_row("github.com", Some("web"))],
        },
    ));

    assert_eq!(
        report.to_string(),
        "GH_TOKEN: works\nEvery sign-in works.\n"
    );
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["secrets"][0]["checkout"], "web");
}

/// Returns a GitHub row for `host` whose check failed, from the table of
/// the file `file`.
fn failed_github_row(host: &str, file: &str) -> Checked {
    let mut row = source_row(
        "GH_TOKEN",
        multiverse::HostSource::GithubLogin {
            host: host.to_owned(),
        },
        Outcome::Failed,
    );
    row.file = Some(PathBuf::from(file));
    row
}

#[test]
fn a_failed_row_for_a_host_other_than_github_com_names_the_file_that_chose_the_host() {
    let report = PreflightResult::from((
        "shop",
        &Preflight {
            checked: vec![failed_github_row(
                "ghe.acme.example",
                "/work/shop/web/mxv.toml",
            )],
        },
    ));

    assert_eq!(
        report.to_string(),
        "GH_TOKEN: sign in with `gh auth login --hostname ghe.acme.example` (the check \"gh auth status --hostname ghe.acme.example\" failed); \"/work/shop/web/mxv.toml\" chose this host, so sign in only if you know it\n\
         1 sign-in is needed before work starts. Run `gh auth login --hostname ghe.acme.example` for the host that a repository chose, then run `mxv preflight` to check again.\n"
    );
}

#[test]
fn a_failed_row_for_github_com_names_no_file() {
    let report = PreflightResult::from((
        "shop",
        &Preflight {
            checked: vec![failed_github_row("github.com", "/work/shop/web/mxv.toml")],
        },
    ));

    assert_eq!(
        report.to_string(),
        "GH_TOKEN: sign in with `gh auth login --hostname github.com` (the check \"gh auth status --hostname github.com\" failed)\n\
         1 sign-in is needed before work starts. Run `gh auth login --hostname github.com`, then run `mxv preflight` to check again.\n"
    );
}

#[test]
fn the_file_that_chose_a_host_is_shown_with_its_control_characters_escaped() {
    let report = PreflightResult::from((
        "shop",
        &Preflight {
            checked: vec![failed_github_row(
                "ghe.acme.example",
                "/work/sh\u{1b}[2Jop/mxv.toml",
            )],
        },
    ));
    let text = report.to_string();

    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(
        text.contains("; \"/work/sh\\u{1b}[2Jop/mxv.toml\" chose this host"),
        "{text:?}"
    );
}
