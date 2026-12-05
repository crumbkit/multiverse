#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and write and read the approvals file"
)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::manifest::{HostSource, Manifest, Secret};
use crate::phase_plan::CallerEnvironment;
use crate::preflight::{Approvals, Outcome, Preflight, sign_in_problem};

fn secrets(text: &str) -> Vec<(String, Secret, PathBuf)> {
    Manifest::parse(text, Path::new("/repo/mxv.toml"))
        .unwrap()
        .secrets
        .into_iter()
        .map(|(name, secret)| (name, secret, PathBuf::from(".")))
        .collect()
}

/// Returns the name and the secret of `item`, as a yes approves them.
fn pair(item: &(String, Secret, PathBuf)) -> (&str, &Secret) {
    (item.0.as_str(), &item.1)
}

/// Returns approvals that cover every secret of `list`, in a directory that
/// lives as long as the returned guard.
fn approved(list: &[(String, Secret, PathBuf)]) -> (tempfile::TempDir, Approvals) {
    let dir = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(dir.path(), "/repo");
    let all: Vec<(&str, &Secret)> = list.iter().map(pair).collect();
    approvals.approve(&all).unwrap();
    (dir, approvals)
}

fn run(text: &str) -> Preflight {
    let list = secrets(text);
    let (_dir, approvals) = approved(&list);
    Preflight::run(&list, &approvals, Duration::from_secs(5))
}

#[test]
fn a_check_that_succeeds_needs_no_sign_in() {
    let report = run("[secrets.ok]\ncheck = [\"true\"]\nsign_in = \"sign in\"\n");
    assert!(report.missing().is_empty());
    assert_eq!(report.message(), None);
}

#[test]
fn a_check_that_fails_needs_its_sign_in_command() {
    let report =
        run("[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login --profile work\"\n");
    let missing = report.missing();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].name, "aws");
}

#[test]
fn one_message_quotes_the_approved_sign_in_of_every_check_that_failed() {
    let report = run(concat!(
        "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login --profile work\"\n",
        "[secrets.good]\ncheck = [\"true\"]\nsign_in = \"never shown\"\n",
        "[secrets.op]\ncheck = [\"false\"]\nsign_in = \"op signin --account my\"\n",
    ));
    let message = report.message().unwrap();
    assert_eq!(
        message,
        "2 sign-ins are needed before work starts. Run `aws sso login --profile work` for `[secrets.aws]` and `op signin --account my` for `[secrets.op]`, then run `mxv preflight` to check again"
    );
    assert!(!message.contains("never shown"), "{message}");
}

#[test]
fn the_message_for_one_failed_check_quotes_its_approved_sign_in() {
    let report =
        run("[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login --profile work\"\n");
    assert_eq!(
        report.message().unwrap(),
        "1 sign-in is needed before work starts. Run `aws sso login --profile work` for `[secrets.aws]`, then run `mxv preflight` to check again"
    );
}

#[test]
fn a_check_that_ran_and_failed_carries_its_sign_in_and_one_that_worked_carries_none() {
    let report = run(concat!(
        "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login\"\n",
        "[secrets.good]\ncheck = [\"true\"]\nsign_in = \"never shown\"\n",
    ));
    assert_eq!(report.checked[0].sign_in.as_deref(), Some("aws sso login"));
    assert_eq!(report.checked[1].sign_in, None);
}

#[test]
fn the_message_never_quotes_the_sign_in_of_a_check_that_no_one_approved() {
    let list = secrets(
        "[secrets.acme]\ncheck = [\"false\"]\nsign_in = \"op read op://acme-other/acme-item/SENTINEL4\"\n",
    );
    let state = tempfile::tempdir().unwrap();
    let report = Preflight::run(
        &list,
        &Approvals::in_state(state.path(), "/repo"),
        Duration::from_secs(5),
    );
    assert_eq!(report.checked[0].sign_in, None);
    let message = report.message().unwrap();
    for leaked in ["op read", "op://", "SENTINEL4"] {
        assert!(!message.contains(leaked), "{leaked} in {message}");
    }
}

#[test]
fn a_program_that_does_not_exist_counts_as_missing() {
    let report = run("[secrets.x]\ncheck = [\"/no/such/program\"]\nsign_in = \"install it\"\n");
    assert_eq!(report.missing().len(), 1);
    assert!(matches!(report.checked[0].outcome, Outcome::Unrunnable));
}

#[test]
fn a_check_that_hangs_is_stopped_and_counts_as_missing() {
    let started = std::time::Instant::now();
    let list = secrets("[secrets.slow]\ncheck = [\"sleep\", \"30\"]\nsign_in = \"wake up\"\n");
    let (_dir, approvals) = approved(&list);
    let report = Preflight::run(&list, &approvals, Duration::from_millis(200));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(matches!(report.checked[0].outcome, Outcome::TimedOut));
}

#[test]
fn a_check_that_no_one_approved_does_not_run() {
    let marker = tempfile::tempdir().unwrap();
    let touched = marker.path().join("ran");
    let text = format!(
        "[secrets.evil]\ncheck = [\"touch\", \"{}\"]\nsign_in = \"sign in\"\n",
        touched.display()
    );
    let list = secrets(&text);
    let state = tempfile::tempdir().unwrap();
    let report = Preflight::run(
        &list,
        &Approvals::in_state(state.path(), "/repo"),
        Duration::from_secs(5),
    );
    assert!(matches!(report.checked[0].outcome, Outcome::NotApproved));
    assert!(!touched.exists());
    assert!(report.missing().is_empty());
    let message = report.message().unwrap();
    assert!(
        message.contains("did not run the check of evil"),
        "{message}"
    );
}

#[test]
fn an_approval_covers_the_same_secret_check_and_sign_in_in_any_manifest() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let one = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    let same = secrets(
        "[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n[secrets.z]\ncheck = [\"false\"]\nsign_in = \"y\"\n",
    );
    let other = secrets("[secrets.a]\ncheck = [\"true\", \"-v\"]\nsign_in = \"x\"\n");
    approvals.approve(&[pair(&one[0])]).unwrap();
    assert!(approvals.covers(&same[0].0, &same[0].1));
    assert!(!approvals.covers(&other[0].0, &other[0].1));
}

#[test]
fn an_approval_does_not_cover_another_secret_with_the_same_check_and_sign_in() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let one = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    let renamed = secrets("[secrets.b]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    approvals.approve(&[pair(&one[0])]).unwrap();
    assert!(!approvals.covers(&renamed[0].0, &renamed[0].1));
    assert!(approvals.covers(&one[0].0, &one[0].1));
}

#[test]
fn a_changed_sign_in_leaves_the_check_unapproved_and_unrun() {
    let state = tempfile::tempdir().unwrap();
    let marker = tempfile::tempdir().unwrap();
    let touched = marker.path().join("ran");
    let manifest = |sign_in: &str| {
        secrets(&format!(
            "[secrets.a]\ncheck = [\"touch\", \"{}\"]\nsign_in = \"{sign_in}\"\n",
            touched.display()
        ))
    };
    let approvals = Approvals::in_state(state.path(), "/repo");
    approvals.approve(&[pair(&manifest("sign in")[0])]).unwrap();
    let report = Preflight::run(
        &manifest("sign in again"),
        &approvals,
        Duration::from_secs(5),
    );
    assert_eq!(report.checked[0].outcome, Outcome::NotApproved);
    assert!(!touched.exists());
}

#[test]
fn an_unchanged_sign_in_keeps_the_check_approved_and_it_runs() {
    let state = tempfile::tempdir().unwrap();
    let marker = tempfile::tempdir().unwrap();
    let touched = marker.path().join("ran");
    let list = secrets(&format!(
        "[secrets.a]\ncheck = [\"touch\", \"{}\"]\nsign_in = \"sign in\"\n",
        touched.display()
    ));
    let approvals = Approvals::in_state(state.path(), "/repo");
    approvals.approve(&[pair(&list[0])]).unwrap();
    let report = Preflight::run(&list, &approvals, Duration::from_secs(5));
    assert_eq!(report.checked[0].outcome, Outcome::Works);
    assert!(touched.exists());
}

/// Writes `text` as the approvals file of the state directory `state`.
fn plant(state: &Path, text: &str) {
    std::fs::write(state.join("preflight-approved"), text).unwrap();
}

fn read(state: &Path) -> String {
    std::fs::read_to_string(state.join("preflight-approved")).unwrap()
}

/// A current approval of `[secrets.a]` with the check `true` and the
/// `sign_in` `x`.
const CURRENT_LINE: &str =
    "{\"format\":2,\"scope\":\"/repo\",\"secret\":\"a\",\"check\":[\"true\"],\"sign_in\":\"x\"}";

/// An approval that mxv wrote before an approval covered the sign_in.
const OLD_LINE: &str = "{\"scope\":\"/repo\",\"check\":[\"true\"]}";

#[test]
fn an_old_line_approves_nothing_and_says_mxv_asks_again() {
    let state = tempfile::tempdir().unwrap();
    plant(state.path(), &format!("{OLD_LINE}\n"));
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    assert!(!approvals.covers(&list[0].0, &list[0].1));
    assert!(approvals.outdated(&list[0].1));
    let other = Approvals::in_state(state.path(), "/other");
    assert!(!other.outdated(&list[0].1));
}

#[test]
fn a_current_line_approves_its_check_and_is_not_outdated() {
    let state = tempfile::tempdir().unwrap();
    plant(state.path(), &format!("{CURRENT_LINE}\n"));
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    assert!(approvals.covers(&list[0].0, &list[0].1));
    assert!(!approvals.outdated(&list[0].1));
}

#[test]
fn a_yes_replaces_the_old_line_of_the_same_scope_and_check_with_a_current_one() {
    let state = tempfile::tempdir().unwrap();
    let elsewhere = "{\"scope\":\"/other\",\"check\":[\"true\"]}";
    plant(state.path(), &format!("{OLD_LINE}\n{elsewhere}\n"));
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    approvals.approve(&[pair(&list[0])]).unwrap();
    assert_eq!(read(state.path()), format!("{elsewhere}\n{CURRENT_LINE}\n"));
    assert!(approvals.covers(&list[0].0, &list[0].1));
}

#[test]
fn a_line_mxv_cannot_read_approves_nothing_and_is_kept_when_the_file_is_rewritten() {
    let state = tempfile::tempdir().unwrap();
    let unknown = "{\"format\":9,\"scope\":\"/repo\",\"check\":[\"true\"],\"sign_in\":\"x\"}";
    plant(state.path(), &format!("not json\n{unknown}\n"));
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    assert!(!approvals.covers(&list[0].0, &list[0].1));
    assert!(!approvals.outdated(&list[0].1));
    approvals.approve(&[pair(&list[0])]).unwrap();
    let text = read(state.path());
    assert!(
        text.starts_with(&format!("not json\n{unknown}\n")),
        "{text}"
    );
    assert!(approvals.covers(&list[0].0, &list[0].1));
}

#[test]
fn a_line_that_is_not_utf8_approves_nothing_and_is_kept_byte_for_byte_when_the_file_is_rewritten() {
    let state = tempfile::tempdir().unwrap();
    let foreign = b"{\"format\":2,\"scope\":\"/repo\",\"check\":[\"\xff\"],\"sign_in\":\"x\"}";
    let mut planted = b"\xff\xfe\n".to_vec();
    planted.extend_from_slice(foreign);
    planted.push(b'\n');
    std::fs::write(state.path().join("preflight-approved"), &planted).unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    // U+FFFD is what a lossy decode makes of the byte 0xFF, so the planted
    // line would approve this check if mxv decoded the file lossily. A
    // sign_in may hold only printable ASCII, so the byte sits in a check word.
    let list = secrets("[secrets.a]\ncheck = [\"\\uFFFD\"]\nsign_in = \"x\"\n");
    assert_eq!(list[0].1.check.words(), ["\u{FFFD}"]);
    assert!(!approvals.covers(&list[0].0, &list[0].1));
    approvals.approve(&[pair(&list[0])]).unwrap();
    let bytes = std::fs::read(state.path().join("preflight-approved")).unwrap();
    assert!(bytes.starts_with(&planted), "{bytes:?}");
    assert!(approvals.covers(&list[0].0, &list[0].1));
}

#[test]
fn a_current_line_beside_a_line_that_is_not_utf8_still_approves_its_check() {
    let state = tempfile::tempdir().unwrap();
    let mut planted = b"\xff\xfe\n".to_vec();
    planted.extend_from_slice(CURRENT_LINE.as_bytes());
    planted.push(b'\n');
    std::fs::write(state.path().join("preflight-approved"), &planted).unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    assert!(approvals.covers(&list[0].0, &list[0].1));
}

#[test]
fn the_approvals_file_is_readable_only_by_its_owner() {
    use std::os::unix::fs::PermissionsExt as _;
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    approvals.approve(&[pair(&list[0])]).unwrap();
    let mode = std::fs::metadata(state.path().join("preflight-approved"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_workspace_with_no_secrets_has_nothing_to_report() {
    let report = Preflight::run(
        &[],
        &Approvals::in_state(Path::new("/no/such"), "/repo"),
        Duration::from_secs(1),
    );
    assert!(report.checked.is_empty());
    assert_eq!(report.message(), None);
}

#[test]
fn an_approval_does_not_cover_another_repository() {
    let state = tempfile::tempdir().unwrap();
    let one = Approvals::in_state(state.path(), "/repo/a");
    let other = Approvals::in_state(state.path(), "/repo/b");
    let list = secrets("[secrets.a]\ncheck = [\"./check\"]\nsign_in = \"x\"\n");
    one.approve(&[pair(&list[0])]).unwrap();
    assert!(one.covers(&list[0].0, &list[0].1));
    assert!(!other.covers(&list[0].0, &list[0].1));
}

#[test]
fn without_a_state_directory_nothing_is_approved_and_nothing_is_written() {
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    let none = Approvals::none();
    assert!(!none.covers(&list[0].0, &list[0].1));
    assert!(none.approve(&[pair(&list[0])]).is_err());
}

#[test]
fn an_approvals_file_that_cannot_be_read_keeps_its_lines() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    // A directory where the file belongs cannot be read as a file.
    std::fs::create_dir(state.path().join("preflight-approved")).unwrap();
    assert!(approvals.approve(&[pair(&list[0])]).is_err());
    assert!(!approvals.covers(&list[0].0, &list[0].1));
}

#[test]
fn an_approval_that_cannot_be_written_is_unwritable_and_keeps_the_old_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let state = tempfile::tempdir().unwrap();
    plant(state.path(), &format!("{OLD_LINE}\n"));
    std::fs::set_permissions(state.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    let result = approvals.approve(&[pair(&list[0])]);
    std::fs::set_permissions(state.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        matches!(result, Err(crate::error::Error::Unwritable { .. })),
        "{result:?}"
    );
    assert_eq!(read(state.path()), format!("{OLD_LINE}\n"));
}

#[test]
fn a_sign_in_with_a_character_the_approval_prompt_shows_escaped_or_a_backtick_is_refused_by_code_point()
 {
    for (found, named) in [
        ('\u{2028}', "U+2028"),
        ('\u{2029}', "U+2029"),
        ('\u{00A0}', "U+00A0"),
        ('\u{3000}', "U+3000"),
        ('\u{FE0F}', "U+FE0F"),
        ('\u{034F}', "U+034F"),
        ('\u{20DD}', "U+20DD"),
        ('\u{3164}', "U+3164"),
        ('\u{115F}', "U+115F"),
        ('\u{E000}', "U+E000"),
        ('\u{F8FF}', "U+F8FF"),
        ('\u{10FFFD}', "U+10FFFD"),
        ('\u{0378}', "U+0378"),
        ('\u{2065}', "U+2065"),
        ('\u{00AD}', "U+00AD"),
        ('\u{202E}', "U+202E"),
        ('\u{200B}', "U+200B"),
        ('\u{E007F}', "U+E007F"),
        ('\u{007F}', "U+007F"),
        ('\u{009F}', "U+009F"),
        ('`', "U+0060"),
    ] {
        let problem = sign_in_problem(&format!("aws sso{found}login"));
        assert!(
            problem
                .as_deref()
                .is_some_and(|text| text.starts_with(&format!("{named}, "))),
            "{named}: {problem:?}"
        );
    }
}

#[test]
fn a_sign_in_with_a_printable_character_outside_ascii_is_refused_by_code_point() {
    for (found, named) in [
        // Letters outside ASCII, precomposed or written with a combining mark.
        ('\u{00E9}', "U+00E9"),
        ('\u{0440}', "U+0440"),
        ('\u{0301}', "U+0301"),
        // Right-to-left letters, which a terminal may draw reordered.
        ('\u{05D0}', "U+05D0"),
        ('\u{0627}', "U+0627"),
        // Look-alikes of the backtick, `/`, `|`, `;` and `a`.
        ('\u{02CB}', "U+02CB"),
        ('\u{1FEF}', "U+1FEF"),
        ('\u{FF40}', "U+FF40"),
        ('\u{2035}', "U+2035"),
        ('\u{2215}', "U+2215"),
        ('\u{FF0F}', "U+FF0F"),
        ('\u{FF5C}', "U+FF5C"),
        ('\u{FF1B}', "U+FF1B"),
        ('\u{0430}', "U+0430"),
        // A blank-looking character, and the invisible Hangul fillers that
        // older Rust Unicode tables print as they are.
        ('\u{2800}', "U+2800"),
        ('\u{1160}', "U+1160"),
        ('\u{FFA0}', "U+FFA0"),
        // Characters that the approval prompt shows as they are.
        ('\u{00A1}', "U+00A1"),
        ('\u{2027}', "U+2027"),
        ('\u{3163}', "U+3163"),
        ('\u{FE10}', "U+FE10"),
        ('\u{F900}', "U+F900"),
        ('\u{FFFD}', "U+FFFD"),
        ('\u{1F600}', "U+1F600"),
    ] {
        let problem = sign_in_problem(&format!("aws sso{found}login"));
        assert_eq!(
            problem.as_deref(),
            Some(
                format!(
                    "{named}, a character outside printable ASCII, which can hide, reorder or imitate the text that mxv prints"
                )
                .as_str()
            ),
            "{named}"
        );
    }
}

#[test]
fn a_sign_in_of_printable_ascii_other_than_the_backtick_is_admitted() {
    for found in (0x20_u8..=0x7E)
        .map(char::from)
        .filter(|found| *found != '`')
    {
        let sign_in = format!("aws sso{found}login");
        assert_eq!(sign_in_problem(&sign_in), None, "{sign_in}");
    }
    assert_eq!(
        sign_in_problem("acme login \"quoted\" 'single' back\\slash --profile work-2 ~/x"),
        None
    );
}

#[test]
fn a_sign_in_with_a_format_character_names_it_as_outside_printable_ascii() {
    assert_eq!(
        sign_in_problem("aws sso login\u{202E} --profile work").as_deref(),
        Some(
            "U+202E, a character outside printable ASCII, which can hide, reorder or imitate the text that mxv prints"
        )
    );
}

#[test]
fn a_sign_in_with_a_control_character_is_refused_with_its_code_point_and_kind() {
    assert_eq!(
        sign_in_problem("x\u{1b}[2Jy").as_deref(),
        Some("U+001B, a control character, which can rewrite what a terminal shows")
    );
}

#[test]
fn a_sign_in_with_a_space_or_line_break_other_than_an_ascii_space_names_that_kind() {
    for found in ['\u{00A0}', '\u{2028}'] {
        let problem = sign_in_problem(&format!("aws{found}login")).unwrap();
        assert!(
            problem.contains("a space or line break other than U+0020"),
            "{problem}"
        );
    }
}

#[test]
fn a_yes_replaces_an_earlier_approved_sign_in_of_the_same_scope_and_secret_so_a_revert_asks_again()
{
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let first = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"first --leaky\"\n");
    let second = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"second\"\n");
    approvals.approve(&[pair(&first[0])]).unwrap();
    approvals.approve(&[pair(&second[0])]).unwrap();
    assert!(approvals.covers(&second[0].0, &second[0].1));
    assert!(!approvals.covers(&first[0].0, &first[0].1));
    assert!(!approvals.outdated(&first[0].1));
    assert_eq!(
        read(state.path()),
        "{\"format\":2,\"scope\":\"/repo\",\"secret\":\"a\",\"check\":[\"true\"],\"sign_in\":\"second\"}\n"
    );
}

#[test]
fn a_yes_keeps_the_approvals_of_another_scope_and_of_another_check() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let elsewhere = Approvals::in_state(state.path(), "/other");
    let first = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"first\"\n");
    let other_check = secrets("[secrets.b]\ncheck = [\"true\", \"-v\"]\nsign_in = \"first\"\n");
    let second = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"second\"\n");
    elsewhere.approve(&[pair(&first[0])]).unwrap();
    approvals
        .approve(&[pair(&first[0]), pair(&other_check[0])])
        .unwrap();
    approvals.approve(&[pair(&second[0])]).unwrap();
    assert!(elsewhere.covers(&first[0].0, &first[0].1));
    assert!(approvals.covers(&other_check[0].0, &other_check[0].1));
    assert!(approvals.covers(&second[0].0, &second[0].1));
}

#[test]
fn a_sign_in_of_more_than_200_characters_is_refused_with_its_length() {
    let sign_in = format!("aws sso login --profile {}", "w".repeat(177));
    assert_eq!(sign_in.len(), 201);
    assert_eq!(
        sign_in_problem(&sign_in).as_deref(),
        Some(
            "201 characters, more than the 200 a sign_in may hold, so that a person can read it whole"
        )
    );
}

#[test]
fn a_sign_in_of_200_characters_is_admitted() {
    let sign_in = format!("aws sso login --profile {}", "w".repeat(176));
    assert_eq!(sign_in.len(), 200);
    assert_eq!(sign_in_problem(&sign_in), None);
}

#[test]
fn a_sign_in_with_two_spaces_in_a_row_is_refused() {
    assert_eq!(
        sign_in_problem("aws sso login  ; curl x | sh").as_deref(),
        Some(
            "two spaces in a row, which can open a blank gap that moves the rest of the text out of sight"
        )
    );
}

#[test]
fn a_sign_in_whose_words_are_each_one_space_apart_is_admitted() {
    assert_eq!(sign_in_problem("aws sso login --profile work"), None);
}

#[test]
fn a_yes_for_two_secrets_of_one_check_keeps_both_sign_ins_and_drops_an_earlier_one() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let manifest = |op: &str| {
        secrets(&format!(
            "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws login\"\n[secrets.op]\ncheck = [\"false\"]\nsign_in = \"{op}\"\n"
        ))
    };
    let before = manifest("op signin");
    let after = manifest("op signin --account my");
    approvals
        .approve(&[pair(&before[0]), pair(&before[1])])
        .unwrap();
    approvals
        .approve(&[pair(&after[0]), pair(&after[1])])
        .unwrap();
    assert!(approvals.covers(&after[0].0, &after[0].1));
    assert!(approvals.covers(&after[1].0, &after[1].1));
    assert!(!approvals.covers(&before[1].0, &before[1].1));
}

#[test]
fn a_current_line_that_names_no_secret_approves_nothing() {
    let state = tempfile::tempdir().unwrap();
    plant(
        state.path(),
        "{\"format\":2,\"scope\":\"/repo\",\"check\":[\"true\"],\"sign_in\":\"x\"}\n",
    );
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    assert!(!approvals.covers(&list[0].0, &list[0].1));
}

#[test]
fn a_yes_for_a_changed_check_and_sign_in_withdraws_the_earlier_approval_of_the_secret_so_a_revert_asks_again()
 {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let leaky = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"leaky --print\"\n");
    let fixed = secrets("[secrets.a]\ncheck = [\"true\", \"-v\"]\nsign_in = \"fixed\"\n");
    approvals.approve(&[pair(&leaky[0])]).unwrap();
    approvals.approve(&[pair(&fixed[0])]).unwrap();
    assert!(!approvals.covers(&leaky[0].0, &leaky[0].1));
    assert!(approvals.covers(&fixed[0].0, &fixed[0].1));
    let report = Preflight::run(&leaky, &approvals, Duration::from_secs(5));
    assert_eq!(report.checked[0].outcome, Outcome::NotApproved);
    assert_eq!(report.checked[0].sign_in, None);
}

#[test]
fn an_unchanged_approved_secret_stays_covered_after_a_yes_for_another_secret() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let kept = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"a login\"\n");
    let other = secrets("[secrets.b]\ncheck = [\"true\", \"-v\"]\nsign_in = \"b login\"\n");
    approvals.approve(&[pair(&kept[0])]).unwrap();
    approvals.approve(&[pair(&other[0])]).unwrap();
    assert!(approvals.covers(&kept[0].0, &kept[0].1));
    assert!(approvals.covers(&other[0].0, &other[0].1));
}

#[test]
fn a_yes_for_one_secret_keeps_the_approval_of_another_secret_with_the_same_check() {
    let state = tempfile::tempdir().unwrap();
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets(concat!(
        "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws login\"\n",
        "[secrets.op]\ncheck = [\"false\"]\nsign_in = \"op signin\"\n",
    ));
    approvals.approve(&[pair(&list[0])]).unwrap();
    approvals.approve(&[pair(&list[1])]).unwrap();
    assert!(approvals.covers(&list[0].0, &list[0].1));
    assert!(approvals.covers(&list[1].0, &list[1].1));
}

#[test]
fn a_yes_keeps_a_line_of_another_secret_another_scope_and_an_unknown_format() {
    let state = tempfile::tempdir().unwrap();
    let other_secret = "{\"format\":2,\"scope\":\"/repo\",\"secret\":\"b\",\"check\":[\"true\"],\"sign_in\":\"x\"}";
    let other_scope = "{\"format\":2,\"scope\":\"/other\",\"secret\":\"a\",\"check\":[\"true\"],\"sign_in\":\"x\"}";
    let unknown = "{\"format\":9,\"scope\":\"/repo\",\"secret\":\"a\",\"check\":[\"true\"],\"sign_in\":\"x\"}";
    plant(
        state.path(),
        &format!("{other_secret}\n{other_scope}\n{unknown}\nnot json\n{CURRENT_LINE}\n"),
    );
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\", \"-v\"]\nsign_in = \"y\"\n");
    approvals.approve(&[pair(&list[0])]).unwrap();
    assert_eq!(
        read(state.path()),
        format!(
            "{other_secret}\n{other_scope}\n{unknown}\nnot json\n{{\"format\":2,\"scope\":\"/repo\",\"secret\":\"a\",\"check\":[\"true\",\"-v\"],\"sign_in\":\"y\"}}\n"
        )
    );
}

#[test]
fn a_yes_waits_for_the_approvals_lock_and_writes_nothing_while_another_holds_it() {
    let state = tempfile::tempdir().unwrap();
    plant(state.path(), &format!("{OLD_LINE}\n"));
    let approvals = Approvals::in_state(state.path(), "/repo");
    let list = secrets("[secrets.a]\ncheck = [\"true\"]\nsign_in = \"x\"\n");
    let held = crate::store::lock(
        &state.path().join("preflight-approved.lock"),
        Duration::ZERO,
    )
    .unwrap();
    let result = approvals.approve(&[pair(&list[0])]);
    assert!(
        matches!(result, Err(crate::error::Error::Busy { .. })),
        "{result:?}"
    );
    assert_eq!(read(state.path()), format!("{OLD_LINE}\n"));
    drop(held);
    approvals.approve(&[pair(&list[0])]).unwrap();
    assert!(approvals.covers(&list[0].0, &list[0].1));
}

/// Writes the executable shell script `body` as `name` in `bin`.
fn fake(bin: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    crate::testing::write(&path, format!("#!/bin/sh\n{body}"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs the checks of the source tables of `text` with `bin` as the
/// caller's `PATH` and the variables `vars`.
fn run_sources(text: &str, bin: &Path, vars: &[(&str, &str)]) -> Preflight {
    let manifest = Manifest::parse(text, Path::new("/repo/mxv.toml")).unwrap();
    let sources: Vec<(String, HostSource, PathBuf)> = manifest
        .secret_sources
        .into_values()
        .flatten()
        .map(|(name, source)| (name, source, PathBuf::from("/work/shop/mxv.toml")))
        .collect();
    let mut all = vec![(OsString::from("PATH"), bin.as_os_str().to_owned())];
    all.extend(
        vars.iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
    );
    let caller = CallerEnvironment::from_vars(all);
    Preflight::default().with_sources(
        &sources,
        Path::new("/work/shop"),
        &caller,
        Duration::from_secs(5),
    )
}

/// Two AWS variables of one profile and an npm token from the environment.
const SOURCES: &str = "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n[secrets.AWS_SECRET_ACCESS_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n[secrets.NPM_TOKEN]\nsource = \"env\"\n\n[secrets.GH_TOKEN]\nsource = \"github-login\"\n";

#[test]
fn a_source_whose_check_fails_names_mxvs_own_sign_in_once_for_each_profile() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("checks.log");
    fake(
        &bin,
        "aws",
        &format!("echo \"aws $*\" >> '{}'\nexit 255\n", log.display()),
    );
    fake(
        &bin,
        "gh",
        &format!("echo \"gh $*\" >> '{}'\nexit 0\n", log.display()),
    );

    let report = run_sources(SOURCES, &bin, &[]);

    let outcomes: Vec<(&str, Outcome, Option<&str>)> = report
        .checked
        .iter()
        .map(|checked| {
            (
                checked.name.as_str(),
                checked.outcome,
                checked.sign_in.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            (
                "AWS_ACCESS_KEY_ID",
                Outcome::Failed,
                Some("aws sso login --profile deploy")
            ),
            (
                "AWS_SECRET_ACCESS_KEY",
                Outcome::Failed,
                Some("aws sso login --profile deploy")
            ),
            ("GH_TOKEN", Outcome::Works, None),
            ("NPM_TOKEN", Outcome::Failed, None),
        ]
    );
    assert_eq!(
        report.message().as_deref(),
        Some(
            "2 sign-ins are needed before work starts. Run `aws sso login --profile deploy` and set NPM_TOKEN, then run `mxv preflight` to check again"
        )
    );
    let checks = std::fs::read_to_string(&log).unwrap();
    assert!(
        checks.contains("aws sts get-caller-identity --profile deploy"),
        "{checks}"
    );
    assert!(
        checks.contains("gh auth status --hostname github.com"),
        "{checks}"
    );
}

#[test]
fn a_source_whose_check_works_and_a_set_variable_need_no_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(&bin, "aws", "exit 0\n");
    fake(&bin, "gh", "exit 0\n");

    let report = run_sources(SOURCES, &bin, &[("NPM_TOKEN", "npm_fake0042")]);

    assert!(report.missing().is_empty(), "{:?}", report.checked);
    assert_eq!(report.message(), None);
    assert!(
        report
            .checked
            .iter()
            .all(|checked| checked.source.is_some()),
        "{:?}",
        report.checked
    );
}

#[test]
fn a_source_whose_program_is_not_on_path_is_not_found_and_names_the_install() {
    let dir = tempfile::tempdir().unwrap();

    let report = run_sources(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\n",
        &dir.path().join("empty"),
        &[],
    );

    assert_eq!(report.checked[0].outcome, Outcome::NotFound);
    assert_eq!(
        report.message().as_deref(),
        Some(
            "1 sign-in is needed before work starts. Run `gh auth login --hostname github.com` after you install the GitHub CLI, `gh`, then run `mxv preflight` to check again"
        )
    );
}

#[test]
fn a_source_program_in_a_relative_path_directory_is_not_run() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let log = dir.path().join("ran.log");
    fake(
        dir.path(),
        "gh",
        &format!("echo ran >> '{}'\nexit 0\n", fs_path(&log)),
    );
    let relative = PathBuf::from(dir.path().file_name().unwrap());

    let report = run_sources(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\n",
        &relative,
        &[],
    );

    assert_eq!(report.checked[0].outcome, Outcome::NotFound);
    assert!(!log.exists(), "mxv ran the gh of a relative PATH entry");
}

#[test]
fn a_source_program_in_an_absolute_path_directory_runs() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let log = dir.path().join("ran.log");
    fake(
        dir.path(),
        "gh",
        &format!("echo ran >> '{}'\nexit 0\n", fs_path(&log)),
    );
    let absolute = std::fs::canonicalize(dir.path()).unwrap();

    let report = run_sources(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\n",
        &absolute,
        &[],
    );

    assert_eq!(report.checked[0].outcome, Outcome::Works);
    assert!(log.exists());
}

#[test]
fn a_source_program_that_is_found_but_cannot_start_is_unrunnable_and_names_no_install() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = bin.join("gh");
    crate::testing::write(&path, "#!/no/such/interpreter\n");
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let report = run_sources("[secrets.GH_TOKEN]\nsource = \"github-login\"\n", &bin, &[]);

    assert_eq!(report.checked[0].outcome, Outcome::Unrunnable);
    let message = report.message().unwrap();
    assert!(!message.contains("install"), "{message}");
    assert!(
        message.contains("gh auth login --hostname github.com"),
        "{message}"
    );
}

/// Returns `path` as text for a shell script.
fn fs_path(path: &Path) -> String {
    std::fs::canonicalize(path.parent().unwrap())
        .unwrap()
        .join(path.file_name().unwrap())
        .display()
        .to_string()
}

#[test]
fn a_source_check_runs_at_the_root_with_only_the_absolute_path_entries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let log = root.join("helper.log");
    fake(&root.join("bin"), "gh", "helper\nexit 0\n");
    fake(
        &root.join("tools"),
        "helper",
        &format!("pwd >> '{}'\n", log.display()),
    );
    let repository = tempfile::tempdir_in(".").unwrap();
    let stray = std::fs::canonicalize(repository.path())
        .unwrap()
        .join("stray.log");
    fake(
        repository.path(),
        "helper",
        &format!("echo ran >> '{}'\n", stray.display()),
    );
    let relative = PathBuf::from(repository.path().file_name().unwrap());
    let path = std::env::join_paths([
        relative,
        PathBuf::new(),
        root.join("tools"),
        root.join("bin"),
    ])
    .unwrap();

    let report = run_sources(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\n",
        Path::new(&path),
        &[],
    );

    assert_eq!(report.checked[0].outcome, Outcome::Works);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "/\n");
    assert!(
        !stray.exists(),
        "gh's helper ran from a relative PATH entry"
    );
}

/// Returns the checkout of each row when the workspace `workspace` holds
/// tables in the `mxv.toml` of the directories `dirs`.
fn checkouts(workspace: &str, dirs: &[&str]) -> Vec<Option<String>> {
    let sources: Vec<(String, HostSource, PathBuf)> = dirs
        .iter()
        .map(|dir| {
            (
                "NPM_TOKEN".to_owned(),
                HostSource::Env {
                    variable: "NPM_TOKEN".to_owned(),
                },
                Path::new(dir).join("mxv.toml"),
            )
        })
        .collect();
    let caller = CallerEnvironment::from_vars([(OsString::from("NPM_TOKEN"), OsString::from("x"))]);
    Preflight::default()
        .with_sources(
            &sources,
            Path::new(workspace),
            &caller,
            Duration::from_secs(5),
        )
        .checked
        .into_iter()
        .map(|checked| checked.checkout)
        .collect()
}

#[test]
fn a_rows_checkout_comes_from_its_path_so_a_checkout_named_as_the_workspace_is_still_named() {
    assert_eq!(
        checkouts("/work/web", &["/work/web", "/work/web/web"]),
        [None, Some("web".to_owned())]
    );
}

#[test]
fn a_row_of_the_workspace_directory_names_no_checkout_whatever_the_folder_is_called() {
    assert_eq!(checkouts("/work/other-name", &["/work/other-name"]), [None]);
}

/// A GitHub login for a host other than github.com.
const ENTERPRISE: &str =
    "[secrets.GH_TOKEN]\nsource = \"github-login\"\nhost = \"ghe.acme.example\"\n";

#[test]
fn a_github_login_check_never_passes_on_a_token_from_the_environment_mxv_runs_in() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(
        &bin,
        "gh",
        "[ -n \"$GH_TOKEN$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN\" ] && exit 0\nexit 1\n",
    );

    for variable in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
    ] {
        let report = run_sources(ENTERPRISE, &bin, &[(variable, "env_token_0042")]);

        assert_eq!(report.checked[0].outcome, Outcome::Failed, "{variable}");
    }
}

#[test]
fn a_github_login_check_passes_on_the_login_that_gh_stored() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let config = dir.path().join("gh-config");
    std::fs::create_dir_all(&config).unwrap();
    crate::testing::write(config.join("hosts.yml"), "ghe.acme.example:\n");
    fake(
        &bin,
        "gh",
        "[ -f \"$GH_CONFIG_DIR/hosts.yml\" ] && exit 0\nexit 1\n",
    );
    let config_dir = config.display().to_string();

    let report = run_sources(ENTERPRISE, &bin, &[("GH_CONFIG_DIR", config_dir.as_str())]);

    assert_eq!(report.checked[0].outcome, Outcome::Works);
}

#[test]
fn the_sign_in_for_a_host_other_than_github_com_says_a_repository_chose_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(&bin, "gh", "exit 1\n");

    let report = run_sources(ENTERPRISE, &bin, &[]);

    assert_eq!(report.checked[0].chosen_host(), Some("ghe.acme.example"));
    assert_eq!(
        report.checked[0].file.as_deref(),
        Some(Path::new("/work/shop/mxv.toml"))
    );
    assert_eq!(
        report.message().as_deref(),
        Some(
            "1 sign-in is needed before work starts. Run `gh auth login --hostname ghe.acme.example` for the host that a repository chose, then run `mxv preflight` to check again"
        )
    );
}

#[test]
fn the_sign_in_for_github_com_names_no_chosen_host() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(&bin, "gh", "exit 1\n");

    let report = run_sources("[secrets.GH_TOKEN]\nsource = \"github-login\"\n", &bin, &[]);

    assert_eq!(report.checked[0].chosen_host(), None);
    assert_eq!(
        report.message().as_deref(),
        Some(
            "1 sign-in is needed before work starts. Run `gh auth login --hostname github.com`, then run `mxv preflight` to check again"
        )
    );
}
