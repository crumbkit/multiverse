use std::net::SocketAddr;

use multiverse::{ProxyError, SyncMode, WorkspaceName};

use super::install::{InstallSteps, Installed, install_with, ran_line};
use super::status::{AuthorityState, start_step};
use super::{ProxyFailure, ProxySummary, Served, displaced_lines, extra_lines, join, warning};

use crate::question::results_tests::{check_steps, check_text};

fn name(text: &str) -> WorkspaceName {
    text.parse().unwrap()
}

fn summary(running: bool, routes: usize, authority: AuthorityState) -> ProxySummary {
    ProxySummary {
        running,
        version: running.then(|| "2.10.0".to_owned()),
        pid: running.then_some(48213),
        http: "127.0.0.1:80".to_owned(),
        https: "127.0.0.1:443".to_owned(),
        authority,
        routes,
        problems: Vec::new(),
    }
}

#[test]
fn the_urls_of_a_workspace_read_as_a_list_in_a_sentence() {
    let one = vec!["web at https://web.a.mxv.localhost".to_owned()];
    assert_eq!(join(&one), "web at https://web.a.mxv.localhost");
    let two = vec!["web at A".to_owned(), "api at B".to_owned()];
    assert_eq!(join(&two), "web at A and api at B");
    let three = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
    assert_eq!(join(&three), "a, b and c");
}

#[test]
fn a_held_address_warns_with_its_code_and_says_the_units_still_run() {
    let address: SocketAddr = "127.0.0.1:80".parse().unwrap();
    let lines = warning(
        &name("reading-list"),
        SyncMode::Start,
        ProxyError::PortHeld {
            address,
            key: "proxy_http",
            config: "/home/a/.config/mxv/config.toml".into(),
        },
    );
    assert!(
        lines[0].starts_with("warning: mxv could not serve the routes of reading-list, because"),
        "{lines:?}"
    );
    assert!(lines[0].contains("is held by another process"), "{lines:?}");
    assert!(
        lines[1].starts_with("Let a person set `proxy_http` in"),
        "{lines:?}"
    );
    assert!(lines[1].contains("The units still run."), "{lines:?}");
    assert!(
        lines[1].ends_with("error code: mxv::proxy::port_held"),
        "{lines:?}"
    );
}

#[test]
fn an_address_that_mxvs_own_silent_caddy_holds_warns_with_the_stop_that_frees_it() {
    let lines = warning(
        &name("reading-list"),
        SyncMode::Start,
        ProxyError::OwnCaddySilent {
            address: "127.0.0.1:8080".parse().unwrap(),
            pid: 4242,
        },
    );
    assert!(
        lines[0].contains("mxv's own Caddy, process 4242,"),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with("Run `mxv proxy stop` and then `mxv proxy start`. "),
        "{lines:?}"
    );
    assert!(
        lines[1].ends_with("error code: mxv::proxy::port_held"),
        "{lines:?}"
    );
}

#[test]
fn a_missing_caddy_warns_with_its_code_and_how_to_install_it() {
    let lines = warning(
        &name("reading-list"),
        SyncMode::Start,
        ProxyError::CaddyMissing {
            named: None,
            reason: "not found".to_owned(),
            config: "/home/a/.config/mxv/config.toml".into(),
        },
    );
    assert!(
        lines[1].starts_with("Let a person install Caddy 2.8 or later, for example with `brew install caddy` and then run `mxv proxy start`, because the command then"),
        "{lines:?}"
    );
    assert!(
        lines[1].ends_with("error code: mxv::proxy::caddy_missing"),
        "{lines:?}"
    );
}

#[test]
fn a_failure_while_routes_leave_says_it_could_not_update_them() {
    let lines = warning(
        &name("reading-list"),
        SyncMode::IfRunning,
        ProxyError::LoadFailed {
            message: "bad route".to_owned(),
        },
    );
    assert!(
        lines[0].contains("could not update the routes of reading-list"),
        "{lines:?}"
    );
    assert!(
        lines[1].ends_with("error code: mxv::proxy::load_failed"),
        "{lines:?}"
    );
}

#[test]
fn a_running_proxy_shows_its_version_pid_and_addresses() {
    let text = summary(true, 2, AuthorityState::Untrusted).to_string();
    assert_eq!(
        text,
        "proxy: running (caddy \"2.10.0\", pid 48213), http 127.0.0.1:80, https 127.0.0.1:443\ncertificate authority: created, not trusted by this machine; let a person at a terminal run `mxv proxy trust`, because the command asks that person to let this machine trust the certificate authority of mxv's proxy, for every app"
    );
}

#[test]
fn a_stopped_proxy_says_whether_routes_wait_for_it() {
    assert_eq!(
        summary(false, 0, AuthorityState::None).to_string(),
        "proxy: not running; no workspace declares a route, and `mxv up` starts it when one does"
    );
    assert_eq!(
        summary(false, 2, AuthorityState::None).to_string(),
        "proxy: not running, although 2 routes exist"
    );
    assert_eq!(
        summary(false, 1, AuthorityState::None).to_string(),
        "proxy: not running, although 1 route exists"
    );
}

#[test]
fn a_trusted_authority_says_this_machine_trusts_it() {
    let text = summary(true, 1, AuthorityState::Trusted).to_string();
    assert!(
        text.ends_with("certificate authority: created, trusted by this machine"),
        "{text}"
    );
}

#[test]
fn nothing_is_said_before_a_lifecycle_verb_syncs() {
    let served = Served::default();
    assert!(served.lines().is_empty());
}

#[test]
fn a_warning_after_a_verb_that_stops_units_does_not_say_they_still_run() {
    let lines = warning(
        &name("reading-list"),
        SyncMode::IfRunning,
        ProxyError::PortHeld {
            address: "127.0.0.1:80".parse().unwrap(),
            key: "proxy_http",
            config: "/home/a/.config/mxv/config.toml".into(),
        },
    );
    assert!(
        lines.iter().all(|line| !line.contains("still run")),
        "{lines:?}"
    );
    assert!(
        lines[0].contains("could not update the routes"),
        "{lines:?}"
    );
}

#[derive(Debug)]
struct Fake(Vec<&'static str>);

impl multiverse::Resolver for Fake {
    fn resolve(&self, name: &str) -> multiverse::Resolution {
        if self.0.contains(&name) {
            multiverse::Resolution::Loopback
        } else {
            multiverse::Resolution::Unresolved
        }
    }
}

#[test]
fn a_workspace_without_extra_hosts_prints_no_line_about_them() {
    assert!(extra_lines(&[], &[], &Fake(Vec::new())).is_empty());
}

#[test]
fn an_extra_host_that_resolves_to_this_machine_prints_only_where_it_is_served() {
    let urls = vec!["web at https://local.app.example.com".to_owned()];
    let hosts = vec!["local.app.example.com".to_owned()];
    assert_eq!(
        extra_lines(&urls, &hosts, &Fake(vec!["local.app.example.com"])),
        ["mxv also serves web at https://local.app.example.com."]
    );
}

#[test]
fn an_extra_host_that_does_not_resolve_to_this_machine_prints_the_line_to_add() {
    let urls = vec!["web at https://local.app.example.com".to_owned()];
    let hosts = vec!["local.app.example.com".to_owned()];
    assert_eq!(
        extra_lines(&urls, &hosts, &Fake(Vec::new())),
        [
            "mxv also serves web at https://local.app.example.com.",
            "note: local.app.example.com does not resolve to this machine; a line for it in /etc/hosts sends that name, which the workspace's mxv.toml chose, to this machine for every program; add this line to /etc/hosts: 127.0.0.1 local.app.example.com"
        ]
    );
}

#[derive(Debug)]
struct Slow;

impl multiverse::Resolver for Slow {
    fn resolve(&self, _: &str) -> multiverse::Resolution {
        multiverse::Resolution::TimedOut
    }
}

#[test]
fn an_extra_host_whose_lookup_times_out_prints_no_line_to_add() {
    let urls = vec!["web at https://local.app.example.com".to_owned()];
    let hosts = vec!["local.app.example.com".to_owned()];
    let lines = extra_lines(&urls, &hosts, &Slow);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1].starts_with("note: the lookup of local.app.example.com did not finish"),
        "{lines:?}"
    );
    assert!(!lines[1].contains("/etc/hosts"), "{lines:?}");
}

/// The calls that the fake steps of an install saw, in order.
type Calls = std::cell::RefCell<Vec<&'static str>>;

fn refused() -> crumbkit::Error {
    crumbkit::Error::from(super::ProxyFailure::TrustFailed {
        ended: "exit status: 1".to_owned(),
    })
}

fn run_install(
    calls: &Calls,
    trusted: &mut dyn FnMut() -> bool,
    can_answer: bool,
    trust_fails: bool,
) -> Result<Installed, crumbkit::Error> {
    install_with(InstallSteps {
        start: &mut || {
            calls.borrow_mut().push("start");
            Ok(true)
        },
        trusted: &mut || {
            calls.borrow_mut().push("trusted");
            Ok(trusted())
        },
        trust: &mut || {
            calls.borrow_mut().push("trust");
            if trust_fails {
                Err(refused())
            } else {
                Ok("Caddy Local Authority".to_owned())
            }
        },
        can_answer,
    })
}

#[test]
fn an_install_on_a_machine_that_trusts_the_authority_asks_nothing() {
    let calls = Calls::default();
    let done = run_install(&calls, &mut || true, false, false).unwrap();
    assert_eq!(*calls.borrow(), ["start", "trusted"]);
    assert_eq!(
        done,
        Installed {
            started: true,
            already_trusted: true,
            authority: None
        }
    );
}

#[test]
fn an_install_without_a_terminal_leaves_caddy_started_and_asks_for_a_person() {
    let calls = Calls::default();
    let error = run_install(&calls, &mut || false, false, false).unwrap_err();
    assert_eq!(*calls.borrow(), ["start", "trusted"]);
    assert!(
        format!("{error:?}").contains("TrustNeedsPerson"),
        "{error:?}"
    );
}

#[test]
fn an_install_at_a_terminal_trusts_the_authority_and_names_it() {
    let calls = Calls::default();
    let done = run_install(&calls, &mut || false, true, false).unwrap();
    assert_eq!(*calls.borrow(), ["start", "trusted", "trust"]);
    assert_eq!(done.authority.as_deref(), Some("Caddy Local Authority"));
    assert!(!done.already_trusted);
}

#[test]
fn a_trust_that_fails_after_caddy_started_is_asked_again_by_the_next_install() {
    let calls = Calls::default();
    run_install(&calls, &mut || false, true, true).unwrap_err();
    assert_eq!(*calls.borrow(), ["start", "trusted", "trust"]);
    let again = Calls::default();
    let done = run_install(&again, &mut || false, true, false).unwrap();
    assert_eq!(*again.borrow(), ["start", "trusted", "trust"]);
    assert!(done.authority.is_some());
}

#[test]
fn a_running_workspace_that_lost_a_name_is_told_to_restart_and_a_stopped_one_is_not() {
    let displaced = vec![name("triage"), name("zeta")];
    let lines = displaced_lines(&name("alpha"), &displaced, &mut |other| {
        other.as_str() == "triage"
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("`mxv restart --workspace triage` gives it the current variables"),
        "{lines:?}"
    );
    assert!(displaced_lines(&name("alpha"), &[], &mut |_| true).is_empty());
}

/// Returns a failure of the proxy for each state that changes its steps,
/// with `text` in each value that a file or another program gives.
pub(crate) fn cases(text: &str) -> Vec<super::ProxyFailure> {
    use super::ProxyFailure;
    let owned = || "it exited with status 1".to_owned();
    let address = || "127.0.0.1:80".parse().unwrap();
    let mut cases: Vec<ProxyFailure> = [
        ProxyError::PortHeld {
            address: address(),
            key: "proxy_http",
            config: text.into(),
        },
        ProxyError::OwnCaddySilent {
            address: address(),
            pid: 4242,
        },
        ProxyError::PortDenied {
            address: address(),
            key: "proxy_http",
            config: text.into(),
        },
        ProxyError::CaddyMissing {
            named: None,
            reason: owned(),
            config: text.into(),
        },
        ProxyError::CaddyMissing {
            named: Some(text.into()),
            reason: owned(),
            config: text.into(),
        },
        ProxyError::CaddyTooOld {
            path: text.into(),
            found: "2.7".to_owned(),
            config: text.into(),
        },
        ProxyError::StartFailed { message: owned() },
        ProxyError::LoadFailed { message: owned() },
        ProxyError::SocketPathTooLong {
            path: text.into(),
            bytes: 200,
        },
    ]
    .map(|error| ProxyFailure::Library(error, &["proxy", "start"]))
    .into();
    for words in [&["proxy", "install"], &["proxy", "trust"]] {
        cases.extend([
            ProxyFailure::Library(
                ProxyError::CaddyMissing {
                    named: None,
                    reason: owned(),
                    config: text.into(),
                },
                words,
            ),
            ProxyFailure::Library(ProxyError::StartFailed { message: owned() }, words),
        ]);
    }
    for words in [
        &["proxy", "forward", "install"],
        &["proxy", "forward", "remove"],
    ] {
        cases.extend([
            ProxyFailure::ForwardNeedsPerson(words),
            ProxyFailure::ForwardHelperMissing(words),
            ProxyFailure::ForwardFailed {
                ended: "exit status: 1".to_owned(),
                words,
            },
        ]);
    }
    cases.push(ProxyFailure::TrustNeedsPerson(&["proxy", "install"]));
    cases
}

#[test]
fn a_change_of_this_machine_or_of_where_the_proxy_listens_is_for_a_person() {
    use crumbkit::{Failure as _, Recovery, Then};
    for failure in cases("/srv/xdg/mxv/config.toml") {
        let starts = matches!(
            failure,
            super::ProxyFailure::Library(
                ProxyError::StartFailed { .. } | ProxyError::LoadFailed { .. },
                _
            )
        );
        let mut steps = failure.alternatives();
        steps.push(failure.recovery());
        for step in steps {
            let person = matches!(
                &step,
                Recovery::After { repair, then: Then::Terminal(_) } if repair.contains("let a person")
            );
            // `mxv proxy check` and `status` only read.
            let reads = matches!(step, Recovery::Run(_));
            assert!(person || starts || reads, "{failure:?}: {step:?}");
        }
    }
}

#[test]
fn a_trust_without_a_proxy_goes_to_the_install_which_starts_one_without_a_route() {
    use crumbkit::{Call, Failure as _, Recovery, Then};
    let failure = super::ProxyFailure::NotRunning;
    let Recovery::After { repair, then } = failure.recovery() else {
        panic!("{failure:?}");
    };
    assert_eq!(then, Then::Terminal(Call::new(&["proxy", "install"])));
    assert!(repair.contains("let a person"), "{repair}");
    assert!(failure.alternatives().is_empty());
}

#[test]
fn a_caddy_that_a_command_does_not_find_leads_back_to_that_command() {
    use crumbkit::{Call, Failure as _, Recovery, Then};
    for words in [
        &["proxy", "start"],
        &["proxy", "install"],
        &["proxy", "trust"],
    ] {
        let failure = super::ProxyFailure::Library(
            ProxyError::CaddyMissing {
                named: None,
                reason: "not found".to_owned(),
                config: "/c/config.toml".into(),
            },
            words,
        );
        assert!(!failure.to_string().contains("brew"), "{failure}");
        let mut steps = failure.alternatives();
        steps.push(failure.recovery());
        for step in steps {
            let Recovery::After { repair, then } = &step else {
                panic!("{step:?}");
            };
            assert_eq!(*then, Then::Terminal(Call::new(words)));
            assert!(repair.starts_with("let a person"), "{repair}");
        }
    }
}

#[test]
fn a_check_that_failed_says_what_a_line_for_a_host_name_does_and_who_chose_the_name() {
    use crumbkit::{Failure as _, Recovery};
    let failure = super::ProxyFailure::CheckFailed {
        failing: 1,
        total: 7,
    };
    let Recovery::After { repair, .. } = failure.recovery() else {
        panic!("{failure:?}");
    };
    for says in [
        "installs or stops a program",
        "to this machine for every program",
        "a repository's mxv.toml chose the name",
        "the workspace that the row names",
    ] {
        assert!(repair.contains(says), "{says}: {repair}");
    }
}

#[test]
fn the_step_of_a_held_address_names_the_key_and_the_config_file_that_the_error_carries() {
    use crumbkit::Failure as _;
    let failure = &cases("/srv/xdg/mxv/config.toml")[0];
    let text = format!("{:?}", failure.recovery());
    assert!(
        text.contains(r#"set `proxy_http` in \"/srv/xdg/mxv/config.toml\""#),
        "{text}"
    );
    assert!(!text.contains("~/.config"), "{text}");
}

#[test]
fn an_install_says_whether_it_started_caddy_or_loaded_the_routes_into_the_one_that_ran() {
    let (http, https): (SocketAddr, SocketAddr) = (
        "127.0.0.1:80".parse().unwrap(),
        "127.0.0.1:443".parse().unwrap(),
    );
    assert_eq!(
        ran_line(true, 2, http, https),
        "mxv started Caddy on 127.0.0.1:80 and 127.0.0.1:443."
    );
    assert_eq!(
        ran_line(false, 2, http, https),
        "Caddy already runs on 127.0.0.1:80 and 127.0.0.1:443; mxv loaded the current routes."
    );
    assert_eq!(
        ran_line(false, 0, http, https),
        "Caddy already runs on 127.0.0.1:80 and 127.0.0.1:443."
    );
}

#[test]
fn an_agent_can_run_each_command_that_the_proxy_names_or_leaves_it_to_a_person() {
    for running in [false, true] {
        for routes in [0, 1] {
            for authority in [
                AuthorityState::None,
                AuthorityState::Trusted,
                AuthorityState::Untrusted,
                AuthorityState::Unknown,
            ] {
                let summary = summary(running, routes, authority);
                check_text(&summary.to_string());
                let step = start_step(&summary);
                assert_eq!(step.is_some(), !running && routes > 0);
                check_steps(step.as_slice());
            }
        }
    }
    let lines = displaced_lines(&name("own"), &[name("triage")], &mut |_| true);
    for line in &lines {
        check_text(line);
    }
    for case in cases("own") {
        if let ProxyFailure::Library(error, _) = case {
            let [_, line] = warning(&name("own"), SyncMode::Start, error)
                .try_into()
                .unwrap();
            assert_eq!(line.matches("`mxv proxy start`").count(), 1, "{line}");
            check_text(&line);
        }
    }
}

#[test]
fn an_untrusted_authority_of_a_proxy_that_does_not_run_is_trusted_by_the_install() {
    let text = summary(false, 1, AuthorityState::Untrusted).to_string();
    assert!(text.contains("run `mxv proxy install`, because"), "{text}");
}
