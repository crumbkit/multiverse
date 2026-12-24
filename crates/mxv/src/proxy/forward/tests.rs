use std::cell::RefCell;
use std::path::{Path, PathBuf};

use multiverse::ForwardVerb;
use multiverse::forward::Forwarder;

use super::{ForwardSteps, explanation, forward_with};

/// What the steps were asked to do, in order.
type Calls = RefCell<Vec<String>>;

fn steps_run(
    calls: &Calls,
    verb: ForwardVerb,
    (can_answer, macos, helper): (bool, bool, Option<PathBuf>),
    helper_ends: Result<(), String>,
    after: Forwarder,
) -> Result<super::ForwardResult, crumbkit::Error> {
    forward_with(
        verb,
        ForwardSteps {
            can_answer,
            macos,
            helper,
            run: &mut |helper: &Path| {
                calls.borrow_mut().push(format!("run {}", helper.display()));
                Ok(helper_ends.clone())
            },
            after: &mut || {
                calls.borrow_mut().push("after".to_owned());
                Ok(after.clone())
            },
        },
    )
}

fn helper() -> Option<PathBuf> {
    Some(PathBuf::from("/opt/mxv/bin/mxv-forward"))
}

#[test]
fn an_install_at_a_terminal_runs_the_helper_and_then_brings_caddy_in_line() {
    let calls = Calls::default();
    let done = steps_run(
        &calls,
        ForwardVerb::Install,
        (true, true, helper()),
        Ok(()),
        Forwarder::Loaded,
    )
    .unwrap();
    assert_eq!(*calls.borrow(), ["run /opt/mxv/bin/mxv-forward", "after"]);
    assert_eq!(done.forwarder, "serving");
    assert!(done.to_string().contains("now has no port"), "{done}");
}

#[test]
fn a_forward_command_without_a_terminal_refuses_before_sudo_runs() {
    let calls = Calls::default();
    let error = steps_run(
        &calls,
        ForwardVerb::Install,
        (false, true, helper()),
        Ok(()),
        Forwarder::Loaded,
    )
    .unwrap_err();
    assert!(calls.borrow().is_empty());
    assert!(
        format!("{error:?}").contains("ForwardNeedsPerson"),
        "{error:?}"
    );
}

#[test]
fn a_forward_command_off_macos_is_refused() {
    let calls = Calls::default();
    let error = steps_run(
        &calls,
        ForwardVerb::Install,
        (true, false, helper()),
        Ok(()),
        Forwarder::Absent,
    )
    .unwrap_err();
    assert!(calls.borrow().is_empty());
    assert!(
        format!("{error:?}").contains("ForwardUnsupported"),
        "{error:?}"
    );
}

#[test]
fn a_missing_helper_is_refused_before_sudo_runs() {
    let calls = Calls::default();
    let error = steps_run(
        &calls,
        ForwardVerb::Install,
        (true, true, None),
        Ok(()),
        Forwarder::Absent,
    )
    .unwrap_err();
    assert!(calls.borrow().is_empty());
    assert!(
        format!("{error:?}").contains("ForwardHelperMissing"),
        "{error:?}"
    );
}

#[test]
fn a_helper_that_fails_leaves_caddy_as_it_was() {
    let calls = Calls::default();
    let error = steps_run(
        &calls,
        ForwardVerb::Uninstall,
        (true, true, helper()),
        Err("exit status: 1".to_owned()),
        Forwarder::Absent,
    )
    .unwrap_err();
    assert_eq!(*calls.borrow(), ["run /opt/mxv/bin/mxv-forward"]);
    assert!(format!("{error:?}").contains("ForwardFailed"), "{error:?}");
}

#[test]
fn a_removal_that_leaves_no_job_says_the_urls_carry_the_port_again() {
    let calls = Calls::default();
    let done = steps_run(
        &calls,
        ForwardVerb::Uninstall,
        (true, true, helper()),
        Ok(()),
        Forwarder::Absent,
    )
    .unwrap();
    assert_eq!(done.command, "remove");
    assert!(
        done.to_string().contains("carries the HTTPS port again"),
        "{done}"
    );
}

#[test]
fn the_install_explains_what_runs_as_root_and_the_background_item_notice() {
    let lines = explanation(ForwardVerb::Install, Path::new("/state/mxv/proxy")).join("\n");
    assert!(
        lines.contains("as root with sudo, which asks for your password"),
        "{lines}"
    );
    assert!(
        lines.contains("127.0.0.1 and ::1 at ports 80 and 443"),
        "{lines}"
    );
    assert!(lines.contains("/state/mxv/proxy"), "{lines}");
    assert!(lines.contains("background item"), "{lines}");
}

#[test]
fn a_forwarder_that_is_not_whole_names_the_check() {
    for command in ["install", "remove"] {
        for forwarder in ["absent", "part-installed", "serving"] {
            let text = super::ForwardResult { command, forwarder }.to_string();
            crate::question::results_tests::check_text(&text);
        }
    }
}
