use std::ops::ControlFlow;
use std::time::Duration;

use super::{run_failure, run_program, run_program_until, stream_program};
use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::ContainerError;
use crate::engine::container::compose::ComposeEnv;

/// Runs `script` with `/bin/sh -c` through [`stream_program`], and keeps
/// each line with whether it came from standard error, until `keep` says
/// to break.
fn streamed(
    script: &str,
    mut keep: impl FnMut(&[(bool, String)]) -> bool,
) -> (Option<std::process::ExitStatus>, Vec<(bool, String)>) {
    let mut lines = Vec::new();
    let status = stream_program(
        "/bin/sh".as_ref(),
        ["-c", script],
        "test",
        (None, None),
        &mut |is_stderr, text| {
            lines.push((is_stderr, text.to_owned()));
            if keep(&lines) {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        },
    )
    .unwrap();
    (status, lines)
}

#[test]
fn a_stream_that_its_reader_breaks_kills_and_reaps_the_program() {
    // The shell prints its pid, then becomes `yes`, which prints until it
    // is killed.
    let (status, lines) = streamed("echo $$; exec yes", |lines| lines.len() < 3);
    assert!(status.is_none());
    let pid: i32 = lines[0].1.parse().unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    // A zombie still answers a test signal, so a pid that no longer
    // answers was reaped.
    assert!(rustix::process::test_kill_process(pid).is_err());
}

/// A `docker` wrapper that does not exec: it starts `sleep` in the
/// background, prints the sleep's process id, and waits for it.
const WRAPPER: &str = "sleep 30 & echo $!; wait";

/// Reports whether the process `pid` is gone within five seconds. A
/// process whose parent was killed is reaped by init, so a process id that
/// no longer answers a test signal belongs to a process that ended.
fn gone_soon(pid: &str) -> bool {
    let pid = rustix::process::Pid::from_raw(pid.parse().unwrap()).unwrap();
    let gone = (0..100).any(|_| {
        let gone = rustix::process::test_kill_process(pid).is_err();
        if !gone {
            crate::clock::pause(Duration::from_millis(50));
        }
        gone
    });
    if !gone {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    gone
}

#[test]
fn a_stream_that_phase_breaks_ends_the_child_a_docker_wrapper_started() {
    let (status, lines) = streamed(WRAPPER, |_| false);
    assert!(status.is_none());
    assert!(
        gone_soon(&lines[0].1),
        "the wrapper's child outlived the stream"
    );
}

#[test]
fn a_stream_that_idles_past_its_deadline_ends_the_child_a_docker_wrapper_started() {
    let mut lines = Vec::new();
    let result = stream_program(
        "/bin/sh".as_ref(),
        ["-c", WRAPPER],
        "test",
        (Some(Duration::from_millis(300)), None),
        &mut |_, text| {
            lines.push(text.to_owned());
            ControlFlow::Continue(())
        },
    );
    assert!(result.is_err(), "{result:?}");
    assert!(
        gone_soon(&lines[0]),
        "the wrapper's child outlived the stream"
    );
}

#[test]
fn a_stream_passes_each_line_while_the_other_stream_waits_for_output() {
    // Standard output stays open and silent after its first line, so a
    // reader that waited on it would hold back standard error's line for
    // the whole sleep.
    let started = now();
    let (status, lines) = streamed(
        "echo out; sleep 0.2; echo err >&2; exec sleep 30",
        |lines| lines.len() < 2,
    );
    assert!(status.is_none());
    assert_eq!(lines, [(false, "out".to_owned()), (true, "err".to_owned())]);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_stream_ends_with_the_programs_exit_once_both_streams_close() {
    let (status, lines) = streamed("printf 'a\\r\\nb'; exit 3", |_| true);
    assert_eq!(status.and_then(|status| status.code()), Some(3));
    assert_eq!(lines, [(false, "a".to_owned()), (false, "b".to_owned())]);
}

#[test]
fn a_reader_that_panics_still_leaves_the_program_killed_and_reaped() {
    let mut pid = None;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stream_program(
            "/bin/sh".as_ref(),
            ["-c", "echo $$; exec sleep 30"],
            "test",
            (None, None),
            &mut |_, text| {
                pid = text.parse::<i32>().ok();
                panic!("the reader failed");
            },
        )
    }));
    assert!(outcome.is_err());
    let pid = rustix::process::Pid::from_raw(pid.unwrap()).unwrap();
    // A zombie still answers a test signal, so a pid that no longer
    // answers was reaped.
    assert!(rustix::process::test_kill_process(pid).is_err());
}

#[test]
fn a_line_longer_than_the_bound_comes_out_in_parts() {
    let most = super::stream::MOST_LINE_BYTES;
    let script = format!("head -c {} /dev/zero | tr '\\000' a", most + 10);
    let (status, lines) = streamed(&script, |_| true);
    assert_eq!(status.and_then(|status| status.code()), Some(0));
    let lengths: Vec<usize> = lines.iter().map(|(_, text)| text.len()).collect();
    assert_eq!(lengths, [most, 10]);
}

#[test]
fn a_stream_with_an_idle_deadline_kills_a_program_that_prints_nothing_for_it() {
    let started = now();
    let mut lines = Vec::new();
    let result = stream_program(
        "/bin/sh".as_ref(),
        ["-c", "echo first; exec sleep 30"],
        "test",
        (Some(Duration::from_millis(300)), None),
        &mut |_, text| {
            lines.push(text.to_owned());
            ControlFlow::Continue(())
        },
    );
    assert!(
        matches!(
            &result,
            Err(crate::engine::container::ContainerError::Failed {
                cause: crate::record::DockerCause::TimedOut,
                ..
            })
        ),
        "{result:?}"
    );
    assert_eq!(lines, ["first"]);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_streamed_program_leads_a_process_group_of_its_own() {
    // A Ctrl-C at the terminal reaches the caller's group and not the
    // program's, so the caller's cancel stops the program.
    let (status, lines) = streamed("echo $$; ps -o pgid= -p $$", |_| true);
    assert_eq!(status.and_then(|status| status.code()), Some(0));
    assert_eq!(lines[1].1.trim(), lines[0].1);
    let own = rustix::process::getpgrp().as_raw_nonzero().get();
    assert_ne!(lines[0].1.parse::<i32>().unwrap(), own);
}

#[test]
fn a_stream_whose_caller_cancels_it_ends_the_child_a_docker_wrapper_started() {
    let cancel = Cancel::new();
    let mut lines = Vec::new();
    let started = now();
    let result = stream_program(
        "/bin/sh".as_ref(),
        ["-c", WRAPPER],
        "test",
        (None, Some(&cancel)),
        &mut |_, text| {
            lines.push(text.to_owned());
            cancel.cancel();
            ControlFlow::Continue(())
        },
    );
    assert!(
        matches!(result, Err(ContainerError::Cancelled { .. })),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        gone_soon(&lines[0]),
        "the wrapper's child outlived the stream"
    );
}

#[test]
fn a_part_of_a_long_line_never_ends_inside_a_utf8_character() {
    let most = super::stream::MOST_LINE_BYTES;
    // One ASCII byte short of the bound, then a two-byte character that
    // the bound would cut in half.
    let script = format!(
        "head -c {} /dev/zero | tr '\\000' a; printf '\\303\\251b'",
        most - 1
    );
    let (status, lines) = streamed(&script, |_| true);
    assert_eq!(status.and_then(|status| status.code()), Some(0));
    let lengths: Vec<usize> = lines.iter().map(|(_, text)| text.len()).collect();
    assert_eq!(lengths, [most - 1, 3]);
    assert_eq!(lines[1].1, "\u{e9}b");
}

#[test]
fn a_broken_stream_returns_soon_when_a_child_of_the_program_holds_its_pipes() {
    // The shell does not exec, and its background `sleep` holds standard
    // output open after the shell is killed.
    let started = now();
    let (status, lines) = streamed("sleep 5 & echo $!; wait", |_| false);
    assert!(status.is_none());
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    let pid: i32 = lines[0].1.parse().unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
}

/// What `docker compose up` printed on standard error for a port that
/// another container publishes, as Docker 29.8 and Compose 5.5 print it.
const PORT_CONFLICT: &str = " Network phase_default Creating \n Container phase-web-1 Creating \n Container phase-web-1 Created \n Container phase-web-1 Starting \nError response from daemon: failed to set up container networking: driver failed programming external connectivity on endpoint phase-web-1 (0123): Bind for 127.0.0.1:47391 failed: port is already allocated\n";

/// What `docker compose up` printed on standard error for an image that
/// the registry does not have.
const PULL_FAILURE: &str = " Image redis:no-such-tag Pulling \n Image redis:no-such-tag Error failed to resolve reference \"docker.io/library/redis:no-such-tag\": not found\nError response from daemon: failed to resolve reference \"docker.io/library/redis:no-such-tag\": not found\n";

/// What `docker compose up --pull never` printed on standard error for an
/// image that Docker does not have.
const MISSING_IMAGE: &str = " Container phase-web-1 Creating \n service:web:1 Error response from daemon: No such image: example:1.0 \nError response from daemon: No such image: example:1.0\n";

/// A value that stands in for a secret.
const SECRET: &str = "hunter2-secret-value";

#[test]
fn a_port_conflict_a_pull_failure_and_a_missing_image_yield_dockers_own_line() {
    assert_eq!(
        super::compose_docker_line(PORT_CONFLICT).as_deref(),
        Some(
            "Error response from daemon: failed to set up container networking: driver failed programming external connectivity on endpoint phase-web-1 (0123): Bind for 127.0.0.1:47391 failed: port is already allocated"
        )
    );
    assert_eq!(
        super::compose_docker_line(PULL_FAILURE).as_deref(),
        Some(
            "Error response from daemon: failed to resolve reference \"docker.io/library/redis:no-such-tag\": not found"
        )
    );
    assert_eq!(
        super::compose_docker_line(MISSING_IMAGE).as_deref(),
        Some("Error response from daemon: No such image: example:1.0")
    );
}

#[test]
fn each_of_dockers_own_error_forms_is_dockers_line() {
    for line in [
        "Error response from daemon: No such container: abc",
        "Error: No such container: abc",
        "error from daemon in stream: Error grabbing logs: EOF",
        "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?",
        "failed to connect to the docker API at unix:///var/run/docker.sock; check if the path is correct and if the daemon is running: dial unix /var/run/docker.sock: connect: no such file or directory",
    ] {
        assert_eq!(
            super::docker_line(&format!("{line}\n")).as_deref(),
            Some(line)
        );
        assert_eq!(
            super::compose_docker_line(&format!("{line}\n")).as_deref(),
            Some(line)
        );
    }
}

#[test]
fn a_line_that_a_container_wrote_never_becomes_dockers_line() {
    for stderr in [
        format!("Error: could not log in with password {SECRET}\n"),
        format!("ERROR token={SECRET}\n"),
        format!("docker: {SECRET}\n"),
        format!("error response from daemon: {SECRET}\n"),
        format!("  Error response from daemon: {SECRET}\n"),
        // A script inside the container wrote a line, then a line that
        // imitates Docker's. Docker prints nothing else when the process it
        // ran fails, so the whole of standard error is not Docker's.
        format!(
            "phase: the secret TOKEN arrived with 3 of 9 bytes\nError response from daemon: {SECRET}\n"
        ),
        format!("cat: write error\nCannot connect to the Docker daemon {SECRET}\n"),
        String::new(),
    ] {
        assert_eq!(super::docker_line(&stderr), None, "{stderr}");
    }
    // Compose prints its own progress lines, so only its last line counts,
    // and only when it is one of Docker's forms.
    for stderr in [
        format!("Error response from daemon: {SECRET}\nweb-1  | Error: {SECRET}\n"),
        format!(" Container phase-web-1 Starting \nError: {SECRET}\n"),
    ] {
        assert_eq!(super::compose_docker_line(&stderr), None, "{stderr}");
    }
}

#[test]
fn a_failed_command_carries_dockers_line_only_when_standard_error_is_dockers_alone() {
    use std::os::unix::process::ExitStatusExt;

    let finished = |stderr: &str| super::Finished {
        status: std::process::ExitStatus::from_raw(1 << 8),
        stdout: String::new(),
        stderr: stderr.to_owned(),
    };
    let docker_line = |stderr: &str| match finished(stderr).ok("secret write", Some("web")) {
        Err(super::Error::Failed { docker_line, .. }) => docker_line,
        other => panic!("{:?}", other.map(drop)),
    };
    assert_eq!(
        docker_line("Error response from daemon: container abc is not running\n").as_deref(),
        Some("Error response from daemon: container abc is not running")
    );
    let leaked = docker_line(&format!("{SECRET}\nError response from daemon: {SECRET}\n"));
    assert_eq!(leaked, None);
}

#[test]
fn the_message_of_a_failed_command_is_kept_to_the_most_bytes_of_a_docker_message() {
    let long = format!("Error response from daemon: {}\n", "x".repeat(10_000));
    let kept = super::message(&long);
    assert!(
        kept.len() <= crate::MOST_DOCKER_MESSAGE_BYTES,
        "{}",
        kept.len()
    );
    assert!(kept.starts_with("\"Error response from daemon: x"));
    assert!(kept.ends_with("...\""));
}

#[test]
fn a_docker_command_whose_descendant_keeps_standard_error_open_returns_once_it_exits() {
    let began = now();
    let finished = run_program(
        "/bin/sh".as_ref(),
        ["-c", "sleep 20 & echo done"],
        ComposeEnv,
        "test",
        Duration::from_secs(30),
    )
    .unwrap();
    let took = began.elapsed();
    assert!(finished.status.success());
    assert_eq!(finished.stdout, "done\n");
    assert!(took < Duration::from_secs(3), "took {took:?}");
}

#[test]
fn a_cancelled_docker_command_returns_cancelled_at_once() {
    let cancel = Cancel::new();
    let canceller = cancel.clone();
    let setter = std::thread::spawn(move || {
        crate::clock::pause(Duration::from_millis(300));
        canceller.cancel();
    });
    let began = now();
    let ran = run_program_until(
        "/bin/sh".as_ref(),
        ["-c", "exec sleep 20"],
        "test",
        Duration::from_secs(30),
        &cancel,
    );
    let took = began.elapsed();
    setter.join().unwrap();
    assert!(
        matches!(ran, Err(ContainerError::Cancelled { .. })),
        "{:?}",
        ran.err()
    );
    assert!(took < Duration::from_millis(300 + 200), "took {took:?}");
}

#[test]
fn a_docker_command_past_its_deadline_fails_as_timed_out() {
    let began = now();
    let ran = run_program(
        "/bin/sh".as_ref(),
        ["-c", "exec sleep 20"],
        ComposeEnv,
        "test",
        Duration::from_secs(1),
    );
    let took = began.elapsed();
    assert!(
        matches!(&ran, Err(ContainerError::Failed { message, .. }) if message.contains("did not finish within 1 seconds")),
        "{:?}",
        ran.as_ref().err()
    );
    assert!(took < Duration::from_secs(4), "took {took:?}");
}

#[test]
fn a_docker_command_whose_wait_fails_fails_as_timed_out_as_a_missed_deadline_does() {
    let failed = run_failure(
        "test",
        Duration::from_secs(30),
        crumbkit_process::RunError::Run(std::io::Error::other("the wait failed")),
    );
    assert!(
        matches!(&failed, ContainerError::Failed { message, .. } if message == "docker did not finish within 30 seconds, so mxv stopped it"),
        "{failed:?}"
    );
    assert!(matches!(
        run_failure(
            "test",
            Duration::from_secs(30),
            crumbkit_process::RunError::Start(std::io::ErrorKind::NotFound.into()),
        ),
        ContainerError::Missing { .. }
    ));
}

#[test]
fn a_stream_whose_reader_pauses_as_the_program_exits_loses_no_output() {
    // The program prints 3,000 lines of 8,000 bytes with their line
    // endings and then `END`, over 16 MiB, which is more than a queue of
    // 2,048 reads of 8 KiB and the pipe hold together. The reader pauses
    // for 1.5 seconds at every hundredth line from line 500 to line 1,300,
    // so one pause starts while the program prints its last bytes and
    // exits. crumbkit-process reads the pipe for only one second after the
    // exit, so every byte must be off the pipe by then.
    let script = "yes \"$(printf '%07999d' 0)\" | head -n 3000; echo END";
    let mut lines = Vec::new();
    let status = stream_program(
        "/bin/sh".as_ref(),
        ["-c", script],
        "test",
        (None, None),
        &mut |_, text| {
            lines.push(text.len());
            if lines.len() % 100 == 0 && (500..=1300).contains(&lines.len()) {
                crate::clock::pause(Duration::from_millis(1500));
            }
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    assert_eq!(status.and_then(|status| status.code()), Some(0));
    assert_eq!(lines.len(), 3001, "the stream lost lines");
    assert!(lines[..3000].iter().all(|length| *length == 7999));
    assert_eq!(lines[3000], "END".len());
}
