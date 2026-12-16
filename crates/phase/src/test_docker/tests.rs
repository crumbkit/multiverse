//! Tests of the tests' docker sweep: the rules by which it finds a temp
//! root and decides that its test run has ended, and what it guarantees
//! when it returns. Only the test of two sweeps at once needs a docker
//! daemon, and it skips as the runner's tests do.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock, write a docker command of their own and start sweeps as processes"
)]
#![expect(
    clippy::disallowed_types,
    reason = "a test holds the sweeps that it starts as processes"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "a test prints why it skips, and a child test prints what its parent test reads there"
)]

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use crate::test_docker::{
    MOST_UNOWNED_AGE, OWNER_FILE, OwnerLock, has_ended, run_record, sweep_left_behind, temp_root_of,
};

fn bases() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/var/folders/ab/T"),
        PathBuf::from("/private/var/folders/ab/T"),
    ]
}

#[test]
fn a_run_record_below_the_temp_directory_lies_in_the_tempfile_directory_below_it() {
    assert_eq!(
        temp_root_of(
            Path::new("/var/folders/ab/T/.tmpA1b2/state/mxv/phase/runs/x.json"),
            &bases()
        ),
        Some(PathBuf::from("/var/folders/ab/T/.tmpA1b2"))
    );
    assert_eq!(
        temp_root_of(
            Path::new("/private/var/folders/ab/T/.tmpA1b2/runs/x.json"),
            &bases()
        ),
        Some(PathBuf::from("/private/var/folders/ab/T/.tmpA1b2"))
    );
}

#[test]
fn a_run_record_below_a_target_tmp_lies_in_the_tempfile_directory_below_it() {
    assert_eq!(
        temp_root_of(
            Path::new("/work/multiverse.worktrees/a/target/tmp/.tmpQ9/state/mxv/phase/runs/x.json"),
            &bases()
        ),
        Some(PathBuf::from(
            "/work/multiverse.worktrees/a/target/tmp/.tmpQ9"
        ))
    );
}

#[test]
fn a_run_record_outside_a_tempfile_directory_lies_in_no_temp_root() {
    for path in [
        "/home/someone/.local/state/mxv/phase/runs/x.json",
        "/var/folders/ab/T/mxv-test-ports/runs/x.json",
        "/var/folders/ab/T/.tmpA1b2",
        "/work/target/tmp/.tmpQ9",
        "/work/target/tmp/other/runs/x.json",
    ] {
        assert_eq!(temp_root_of(Path::new(path), &bases()), None, "{path}");
    }
}

#[test]
fn the_run_record_label_is_found_under_any_prefix_that_phase_accepts() {
    let labels = |key: &str, value: &str| BTreeMap::from([(key.to_owned(), value.to_owned())]);
    assert_eq!(
        run_record(&labels("mxv.run-record", "/t/.tmp1/runs/x.json")),
        Some(Path::new("/t/.tmp1/runs/x.json"))
    );
    assert_eq!(
        run_record(&labels("example.run-record", "/t/.tmp1/runs/x.json")),
        Some(Path::new("/t/.tmp1/runs/x.json"))
    );
    assert_eq!(run_record(&labels("Mxv.run-record", "/t/x.json")), None);
    assert_eq!(run_record(&labels(".run-record", "/t/x.json")), None);
    assert_eq!(
        run_record(&labels("mxv.run-record", "relative/x.json")),
        None
    );
    assert_eq!(run_record(&labels("mxv.workspace-id", "/t/x.json")), None);
}

#[test]
fn a_temp_root_that_no_longer_exists_has_ended() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(".tmpgone");
    assert!(has_ended(&root, SystemTime::now()));
}

#[test]
fn a_temp_root_whose_owner_file_is_locked_has_not_ended() {
    let root = tempfile::tempdir().unwrap();
    let _owner = OwnerLock::take(root.path());
    assert!(!has_ended(root.path(), SystemTime::now()));
}

#[test]
fn a_temp_root_whose_owner_file_nobody_locks_has_ended() {
    let root = tempfile::tempdir().unwrap();
    let owner = OwnerLock::take(root.path());
    owner.release();
    assert!(root.path().join(OWNER_FILE).exists());
    assert!(has_ended(root.path(), SystemTime::now()));
}

#[test]
fn a_temp_root_without_an_owner_file_ends_only_once_it_is_older_than_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let now = SystemTime::now();
    assert!(!has_ended(root.path(), now));
    assert!(!has_ended(
        root.path(),
        now + MOST_UNOWNED_AGE - Duration::from_secs(60)
    ));
    assert!(has_ended(
        root.path(),
        now + MOST_UNOWNED_AGE + Duration::from_secs(60)
    ));
}

/// The line that a sweeping child prints once it waits for its start.
const WAITING: &str = "waiting-to-sweep";

/// A test process that sweeps once when [`Sweeper::start`] tells it to.
struct Sweeper(Child);

impl Sweeper {
    /// Starts the process, with `path` in front of its `PATH` when given,
    /// and returns once it waits for its start.
    fn waiting(path: Option<&Path>) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "test_docker_tests::a_child_that_sweeps_once_when_it_is_told",
                "--ignored",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(path) = path {
            command.env("PATH", format!("{}:/usr/bin:/bin", path.display()));
        }
        let mut child = command.spawn().unwrap();
        let mut printed = BufReader::new(child.stdout.as_mut().unwrap());
        let mut line = String::new();
        // The test runner may print its own words on the same line first.
        while !line.trim_end().ends_with(WAITING) {
            line.clear();
            assert_ne!(
                printed.read_line(&mut line).unwrap(),
                0,
                "the child ended before it waited"
            );
        }
        Self(child)
    }

    /// Tells the process to sweep, and to check afterwards that docker no
    /// longer lists the container `id`.
    fn start(&mut self, id: &str) {
        writeln!(self.0.stdin.as_mut().unwrap(), "{id}").unwrap();
    }

    /// Returns what the process printed once it has ended.
    fn ended(self) -> Output {
        self.0.wait_with_output().unwrap()
    }
}

/// The process of a [`Sweeper`]. It reads a container's id from standard
/// input, sweeps, and fails when docker still lists the container. Without
/// an id it does nothing.
#[test]
#[ignore = "a child process of the tests of the sweep, which start it themselves"]
fn a_child_that_sweeps_once_when_it_is_told() {
    println!("{WAITING}");
    let mut id = String::new();
    std::io::stdin().read_line(&mut id).unwrap();
    let id = id.trim();
    if id.is_empty() {
        return;
    }
    sweep_left_behind(&[]);
    let listed = docker(&["container", "ls", "--all", "--quiet", "--no-trunc"]).unwrap();
    assert!(
        !listed.lines().any(|line| line == id),
        "the sweep returned and the container {id} still exists"
    );
}

/// Runs the real `docker <args>` and returns its standard output when it
/// succeeded.
fn docker(args: &[&str]) -> Option<String> {
    let output = Command::new("docker").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Docker takes one to two seconds to remove the container's 200,000 files,
/// so a second sweep that does not wait for the first meets a removal that
/// is under way.
#[test]
fn two_sweeps_at_once_each_return_only_once_the_left_behind_container_is_gone() {
    const IMAGE: &str = "busybox:1.37.0";
    if docker(&["image", "inspect", IMAGE]).is_none() {
        println!("skipping: no docker daemon answers, or {IMAGE} is not pulled");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let owner = OwnerLock::take(root.path());
    let label = format!(
        "mxv.run-record={}",
        root.path().join("runs/x.json").display()
    );
    let files = "mkdir /files && cd /files && seq 200000 | xargs touch";
    let id = docker(&["create", "--label", &label, IMAGE, "sh", "-c", files]).unwrap();
    let filled = docker(&["start", "--attach", &id]);
    let mut sweepers = [Sweeper::waiting(None), Sweeper::waiting(None)];
    owner.release();

    for sweeper in &mut sweepers {
        sweeper.start(&id);
    }
    let ended = sweepers.map(Sweeper::ended);

    let _ = docker(&["rm", "--force", "--volumes", "--", &id]);
    assert!(filled.is_some(), "the container did not write its files");
    for output in ended {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Sweeps in a process whose `docker` lists the container `left` of an
/// ended test run and refuses to remove it. After the refusal docker lists
/// `after`.
fn sweep_with_a_refused_removal(after: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    OwnerLock::take(dir.path()).release();
    let record = dir.path().join("runs/x.json");
    let script = format!(
        r#"#!/bin/sh
case "$1 $2" in
"container ls") if [ -e "$0.refused" ]; then echo '{after}'; else echo left; fi ;;
"container inspect") printf '"left"\t"/left-name"\t{{"mxv.run-record":"{record}"}}\n' ;;
"rm --force") : > "$0.refused"; echo 'the answer of docker' >&2; exit 1 ;;
esac
"#,
        record = record.display()
    );
    let command = dir.path().join("docker");
    std::fs::write(&command, script).unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut sweeper = Sweeper::waiting(Some(dir.path()));
    sweeper.start("another");
    let output = sweeper.ended();
    assert!(
        dir.path().join("docker.refused").exists(),
        "the sweep did not try to remove the container"
    );
    output
}

#[test]
fn a_sweep_fails_with_dockers_answer_when_a_container_it_listed_still_exists() {
    let output = sweep_with_a_refused_removal("left");
    let printed = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{printed}");
    assert!(printed.contains("left-name"), "{printed}");
    assert!(printed.contains("the answer of docker"), "{printed}");
}

#[test]
fn a_sweep_returns_when_a_container_that_docker_did_not_remove_for_it_is_gone() {
    let output = sweep_with_a_refused_removal("");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
