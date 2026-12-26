use std::path::Path;

use multiverse::phase::Cancel;
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};

use super::{Act, Kind, Open, act, cancels};

#[test]
fn each_kind_of_work_is_cancelled_by_its_own_signals() {
    let table = [
        (Kind::Build, SIGINT, true),
        (Kind::Build, SIGHUP, true),
        (Kind::Build, SIGQUIT, true),
        (Kind::Build, SIGTERM, true),
        (Kind::Task, SIGINT, false),
        (Kind::Task, SIGHUP, false),
        (Kind::Task, SIGQUIT, false),
        (Kind::Task, SIGTERM, true),
        (Kind::Command, SIGINT, false),
        (Kind::Command, SIGHUP, false),
        (Kind::Command, SIGQUIT, false),
        (Kind::Command, SIGTERM, true),
        (Kind::Grouped, SIGINT, true),
        (Kind::Grouped, SIGHUP, true),
        (Kind::Grouped, SIGQUIT, true),
        (Kind::Grouped, SIGTERM, true),
        (Kind::SandboxedCommand, SIGINT, true),
        (Kind::SandboxedCommand, SIGHUP, true),
        (Kind::SandboxedCommand, SIGQUIT, true),
        (Kind::SandboxedCommand, SIGTERM, true),
        (Kind::Follow, SIGINT, true),
        (Kind::Follow, SIGHUP, true),
        (Kind::Follow, SIGQUIT, true),
        (Kind::Follow, SIGTERM, true),
    ];
    for (kind, signal, expected) in table {
        assert_eq!(cancels(kind, signal), expected, "{kind:?} on {signal}");
    }
}

#[test]
fn a_task_or_a_command_in_a_process_group_of_its_own_is_grouped_work() {
    assert_eq!(Kind::Task.in_own_group(true), Kind::Grouped);
    assert_eq!(Kind::Command.in_own_group(true), Kind::Grouped);
    assert_eq!(Kind::Task.in_own_group(false), Kind::Task);
    assert_eq!(Kind::Command.in_own_group(false), Kind::Command);
    assert_eq!(
        Kind::SandboxedCommand.in_own_group(true),
        Kind::SandboxedCommand
    );
    assert_eq!(Kind::Build.in_own_group(true), Kind::Build);
}

/// Returns open work of `kind` and the cancel flag that it watches.
fn open(kind: Kind) -> (Option<Open>, Cancel) {
    let cancel = Cancel::new();
    (Some(Open::new(kind, &cancel)), cancel)
}

#[test]
fn a_signal_with_no_work_open_ends_mxv() {
    assert!(matches!(act(&mut None, false, SIGINT), Act::End));
}

#[test]
fn an_interrupt_while_a_child_holds_the_terminal_reaches_the_child_alone() {
    assert!(matches!(act(&mut None, true, SIGINT), Act::Wait));
    assert!(matches!(act(&mut None, true, SIGTERM), Act::End));
    assert!(matches!(act(&mut None, true, SIGHUP), Act::End));
}

#[test]
fn a_signal_that_cancels_the_open_work_records_itself_before_the_flag_is_set() {
    let (mut work, cancel) = open(Kind::Build);

    let Act::Cancel(flag) = act(&mut work, false, SIGTERM) else {
        panic!("SIGTERM did not cancel a build");
    };

    let work = work.unwrap();
    assert_eq!(work.cancelled_by, Some(SIGTERM));
    assert!(work.heard);
    assert!(!cancel.is_cancelled(), "the thread sets the flag itself");
    flag.cancel();
    assert!(cancel.is_cancelled());
}

#[test]
fn a_second_signal_while_the_work_stops_ends_mxv_at_once() {
    let (mut work, _cancel) = open(Kind::Build);
    assert!(matches!(act(&mut work, false, SIGINT), Act::Cancel(_)));

    assert!(matches!(act(&mut work, false, SIGINT), Act::Insist(_)));
    assert_eq!(work.unwrap().cancelled_by, Some(SIGINT));
}

#[test]
fn a_signal_that_does_not_cancel_the_open_work_is_heard_and_mxv_waits() {
    let (mut work, cancel) = open(Kind::Task);

    assert!(matches!(act(&mut work, false, SIGINT), Act::Wait));
    assert!(matches!(act(&mut work, false, SIGINT), Act::Wait));

    let work = work.unwrap();
    assert_eq!(work.cancelled_by, None);
    assert!(work.heard);
    assert!(!cancel.is_cancelled());
}

/// Returns every Rust file under `directory`, at any depth.
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads mxv's own source files"
)]
fn rust_files(directory: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads mxv's own source files"
)]
fn only_the_signals_module_installs_signal_handlers() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let own = [source.join("signals.rs"), source.join("signals")];
    let others: Vec<String> = rust_files(&source)
        .into_iter()
        .filter(|path| !own.iter().any(|mine| path.starts_with(mine)))
        .filter(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            text.contains("signal_hook") || text.contains("sigaction")
        })
        .map(|path| path.display().to_string())
        .collect();

    assert!(others.is_empty(), "{others:?} handle signals");
}
