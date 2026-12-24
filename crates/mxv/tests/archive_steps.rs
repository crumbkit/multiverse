//! End-to-end tests of the next steps of a refused `mxv archive`, `mxv
//! restore` and `mxv remove --archived`, for each state in which a refusal
//! can arise. Each test provokes the refusal, makes the repair that a step
//! names, runs the step as it prints, from outside the workspace, and goes
//! on until the refused command has done its work.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write, move and delete the files that a person would"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "these tests wait for the question before they answer, which the snapshot harness cannot do"
)]
mod terminal;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};
use crate::terminal::{document, script_args};

const ARCHIVE: &[&str] = &["archive", "-w", "triage", "--yes"];
const RESTORE: &[&str] = &["restore", "triage", "--yes"];
const REMOVE: &[&str] = &["remove", "--archived", "triage", "--yes"];

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// A temporary directory with the repository `app` and, below `mxv/`, the
/// workspace `triage` of it.
struct Setup {
    dir: TempDir,
}

/// How a workspace's checkout is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A clone, as `mxv new` makes it.
    Clone,
    /// A worktree of the repository, as an older mxv made it.
    Worktree,
}

impl Setup {
    fn new() -> Self {
        Self::of(Kind::Clone)
    }

    fn of(kind: Kind) -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let source = repository(&setup.root());
        match kind {
            Kind::Clone => setup.done(&["new", "triage", "--repo", "app"]),
            Kind::Worktree => setup.worktree(&source),
        }
        setup
    }

    fn worktree(&self, source: &Path) {
        let checkout = self.checkout();
        fs::create_dir_all(self.workspace()).unwrap();
        let at = checkout.to_str().unwrap();
        git(
            source,
            &[
                "worktree",
                "add",
                "--quiet",
                "--no-track",
                "-b",
                "triage",
                at,
                "origin/main",
            ],
        );
        let record = json!({
            "version": 1,
            "name": "triage",
            "path": self.workspace(),
            "checkouts": [{
                "name": "app",
                "backend": "git",
                "source": source,
                "path": checkout,
                "branch": "triage",
                "base": "refs/remotes/origin/main",
                "commit": self.head(),
            }],
        });
        write(&self.record(), &record.to_string());
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn source(&self) -> PathBuf {
        self.root().join("app")
    }

    fn workspace(&self) -> PathBuf {
        self.root().join("mxv/triage")
    }

    fn checkout(&self) -> PathBuf {
        self.workspace().join("app")
    }

    fn record(&self) -> PathBuf {
        self.root().join("state/mxv/workspaces/triage.json")
    }

    fn archive_record(&self) -> PathBuf {
        self.root().join("state/mxv/archives/triage/archive.json")
    }

    fn head(&self) -> String {
        git(&self.checkout(), &["rev-parse", "HEAD"])
            .trim()
            .to_owned()
    }

    /// Commits a file in the checkout, and returns the commit.
    fn commit(&self) -> String {
        write(&self.checkout().join("local.txt"), "only here\n");
        git(&self.checkout(), &["add", "local.txt"]);
        git(&self.checkout(), &["commit", "--quiet", "-m", "Local"]);
        self.head()
    }

    /// Returns the variables of each run, with `path` as its `PATH`.
    fn variables(&self, path: &str) -> Vec<(String, String)> {
        let root = self.root();
        let directories = [
            ("HOME", "home"),
            ("MXV_ROOT", "mxv"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
        ]
        .map(|(name, dir)| (name.to_owned(), root.join(dir).display().to_string()));
        let git = GIT_ENV
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
        directories
            .into_iter()
            .chain(git)
            .chain([("PATH".to_owned(), path.to_owned())])
            .collect()
    }

    /// Returns `command` at the root with the variables of each run.
    fn with_variables(&self, command: Command, path: &str) -> Command {
        command
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables(path))
    }

    /// Runs `mxv` with `args` and `--json` at the root, which is outside the
    /// workspace, and returns the exit code and the document.
    fn run(&self, args: &[&str]) -> (i32, Value) {
        self.run_with(args, PATH)
    }

    fn run_with(&self, args: &[&str], path: &str) -> (i32, Value) {
        grants::before(&self.root().join("state/mxv"), args);
        let command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .arg("--json");
        let output = self.with_variables(command, path).output().unwrap();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args`, which finishes.
    fn done(&self, args: &[&str]) {
        let (exit, document) = self.run(args);
        assert_eq!(exit, 0, "{args:?}: {document}");
    }

    /// Runs `mxv` with `args`, which fails with `code`, and returns its steps,
    /// the recovery first.
    fn refused(&self, args: &[&str], code: &str) -> Vec<Value> {
        let (exit, document) = self.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["code"], code, "{document}");
        steps(&document)
    }

    /// Answers yes to `mxv` with `args` in a terminal, once it asks, and
    /// returns the exit code and the document.
    fn answered(&self, args: &[&str]) -> (i32, Value) {
        let words: Vec<String> = std::iter::once(env!("CARGO_BIN_EXE_mxv"))
            .chain(args.iter().copied())
            .chain(["--json"])
            .map(str::to_owned)
            .collect();
        let mut child = std::process::Command::new("script")
            .args(script_args(&words))
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables(PATH))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (mut shown, mut chunk) = (Vec::new(), [0; 4096]);
        while !String::from_utf8_lossy(&shown).contains("[y/N]") {
            let count = stdout.read(&mut chunk).unwrap();
            let text = String::from_utf8_lossy(&shown);
            assert_ne!(count, 0, "{args:?} ended before it asked: {text}");
            shown.extend_from_slice(&chunk[..count]);
        }
        writeln!(stdin, "y").unwrap();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        drop(stdin);
        let code = child.wait().unwrap().code().unwrap();
        (code, document(&args.join(" "), &rest))
    }

    /// Takes `step`, whose repair the test has made, with `values` in place
    /// of the placeholders, and returns the exit code and the document. A
    /// `retry` runs `caller`, the refused command, and a command that asks
    /// without a terminal is run as its own refusal says.
    fn take(&self, step: &Value, caller: &[&str], values: &[(&str, &str)]) -> (i32, Value) {
        let step = if step["kind"] == "after" {
            &step["then"]
        } else {
            step
        };
        if step["kind"] == "retry" {
            return self.run(caller);
        }
        let line = step["call"].as_str().unwrap_or_else(|| panic!("{step}"));
        let words: Vec<&str> = line
            .split(' ')
            .skip(1)
            // A refusal of `mxv --json` repeats the flag.
            .filter(|word| *word != "--json")
            .map(|word| {
                let value = values.iter().find(|(name, _)| *name == word);
                value.map_or(word, |(_, value)| *value)
            })
            .collect();
        if step["kind"] == "terminal" {
            return self.answered(&words);
        }
        let (exit, document) = self.run(&words);
        if document["code"] == "mxv::confirmation::needs_yes" {
            assert!(!words.contains(&"--yes"), "{document}");
            return self.take(&document["recovery"], caller, values);
        }
        (exit, document)
    }

    /// Takes `step`, a dry run, which succeeds and leaves the archive.
    fn looks(&self, step: &Value) {
        assert!(line(step).ends_with(" --dry-run"), "{step}");
        let (exit, document) = self.take(step, &[], &[]);
        assert_eq!(exit, 0, "{step}: {document}");
        assert!(self.archive_record().exists(), "{step}");
    }

    /// Takes `step`, which succeeds, and then runs `caller`, which succeeds
    /// too.
    fn follow(&self, step: &Value, caller: &[&str]) {
        let (exit, document) = self.take(step, caller, &[]);
        assert_eq!(exit, 0, "{step}: {document}");
        self.done(caller);
    }

    /// Moves the archived workspace's record, archive and pin back beside
    /// the workspace that a restore rebuilt, as a restore that stopped before
    /// it deleted the archive leaves them.
    fn stop_restore_before_its_deletion(&self) {
        self.done(ARCHIVE);
        let saved = fs::read_to_string(self.archive_record()).unwrap();
        self.done(RESTORE);
        write(&self.archive_record(), &saved);
        let checkout = &read_json(&self.archive_record())["checkouts"][0];
        let mirror = PathBuf::from(checkout["mirror"].as_str().unwrap());
        let text = |key: &str| checkout[key].as_str().unwrap();
        git(&mirror, &["update-ref", text("pin"), text("commit")]);
    }

    /// Gives the archive the state `state`.
    fn mark(&self, state: &str) {
        let mut record = read_json(&self.archive_record());
        record["state"] = state.into();
        write(&self.archive_record(), &record.to_string());
    }

    /// Returns the directory of the mirrors.
    fn mirrors(&self) -> PathBuf {
        self.root().join("data/mxv/mirrors")
    }

    fn delete_pin(&self) {
        let checkout = &read_json(&self.archive_record())["checkouts"][0];
        let holder = checkout["mirror"].as_str().or(checkout["source"].as_str());
        let pin = checkout["pin"].as_str().unwrap();
        git(Path::new(holder.unwrap()), &["update-ref", "-d", pin]);
    }

    /// Moves `from` away, and returns where it is.
    fn moved(&self, from: &Path) -> PathBuf {
        let to = self.root().join("moved");
        fs::rename(from, &to).unwrap();
        to
    }
}

/// Returns the steps of `failure`, the recovery first.
fn steps(failure: &Value) -> Vec<Value> {
    let others = failure["alternatives"].as_array().into_iter().flatten();
    std::iter::once(&failure["recovery"])
        .chain(others)
        .cloned()
        .collect()
}

/// Returns the command line of `step`, or `retry`.
fn line(step: &Value) -> &str {
    let step = if step["kind"] == "after" {
        &step["then"]
    } else {
        step
    };
    step["call"]
        .as_str()
        .unwrap_or_else(|| step["kind"].as_str().unwrap())
}

fn lines(steps: &[Value]) -> Vec<&str> {
    steps.iter().map(line).collect()
}

/// Returns the repair of `step`.
fn repair(step: &Value) -> &str {
    step["repair"].as_str().unwrap()
}

/// Runs the git command that the repair of `step` holds between backticks,
/// with `value` in place of its placeholder.
fn run_git(step: &Value, value: &str) {
    let command = repair(step).split('`').nth(1).unwrap();
    let words: Vec<&str> = command
        .split(' ')
        .skip(1)
        .map(|word| if word.starts_with('<') { value } else { word })
        .collect();
    assert!(command.starts_with("git "), "{command}");
    git(Path::new("/"), &words);
}

const NAME_TAKEN: &str = "mxv::archive::name_taken";
const UNUSABLE: &str = "mxv::archive::checkout_unusable";
const RESTORE_NAME_TAKEN: &str = "mxv::restore::name_taken";
const REMOVE_ARCHIVE: &str = "mxv remove --archived triage";
const LOOK_AT_ARCHIVE: &str = "mxv remove --archived triage --dry-run";
const LOOK_AT_RESTORE: &str = "mxv restore triage --dry-run";

/// Checks that a person takes `step` in a terminal.
fn for_a_person(step: &Value) {
    assert_eq!(step["then"]["kind"], "terminal", "{step}");
    assert!(!line(step).contains("--yes"), "{step}");
}

/// Checks that `steps` are one repair in words, which names no command, and
/// then the refused command again.
fn only_words(steps: &[Value]) {
    assert_eq!(lines(steps), ["retry"], "{steps:?}");
    assert!(!repair(&steps[0]).contains('`'), "{steps:?}");
}

#[test]
fn a_name_that_an_older_archive_holds_is_freed_by_the_removal_that_says_what_it_deletes() {
    let setup = Setup::new();
    setup.done(ARCHIVE);
    setup.done(&["new", "triage", "--repo", "app"]);

    let steps = setup.refused(ARCHIVE, NAME_TAKEN);

    assert_eq!(lines(&steps), [LOOK_AT_ARCHIVE, REMOVE_ARCHIVE]);
    for_a_person(&steps[1]);
    assert!(repair(&steps[1]).contains("deletes the archive with the commits"));
    setup.looks(&steps[0]);
    // The restore that the refusal named before fails for the same name.
    setup.refused(RESTORE, RESTORE_NAME_TAKEN);
    setup.follow(&steps[1], ARCHIVE);
    assert!(!setup.workspace().exists());
}

#[test]
fn a_name_that_a_stopped_restore_left_taken_is_freed_by_the_restore_that_a_person_confirms() {
    for emptied in [false, true] {
        let setup = Setup::new();
        setup.commit();
        setup.stop_restore_before_its_deletion();
        if emptied {
            // The directory is there, so the restore takes the workspace for
            // whole, and only the archive still holds the commit.
            fs::remove_dir_all(setup.checkout()).unwrap();
            fs::create_dir(setup.checkout()).unwrap();
        }

        let steps = setup.refused(ARCHIVE, NAME_TAKEN);

        assert_eq!(lines(&steps), [LOOK_AT_RESTORE, "mxv restore triage"]);
        setup.looks(&steps[0]);
        for_a_person(&steps[1]);
        assert!(repair(&steps[1]).contains("deletes the archive"));
        assert!(repair(&steps[1]).contains("every commit and file that you need"));
        if !emptied {
            setup.follow(&steps[1], ARCHIVE);
        }
    }
}

#[test]
fn a_restored_workspace_whose_checkout_is_gone_is_archived_once_it_is_back() {
    let setup = Setup::new();
    setup.stop_restore_before_its_deletion();
    let moved = setup.moved(&setup.checkout());

    let steps = setup.refused(ARCHIVE, NAME_TAKEN);

    assert_eq!(lines(&steps), [LOOK_AT_RESTORE, "mxv restore triage"]);
    assert!(repair(&steps[0]).contains(setup.checkout().to_str().unwrap()));
    fs::rename(&moved, setup.checkout()).unwrap();
    setup.looks(&steps[0]);
    for_a_person(&steps[1]);
    setup.follow(&steps[1], ARCHIVE);
}

#[test]
fn a_restored_workspace_whose_checkout_is_gone_for_good_leaves_the_name_to_its_archive() {
    let setup = Setup::new();
    let commit = setup.commit();
    setup.stop_restore_before_its_deletion();
    fs::remove_dir_all(setup.checkout()).unwrap();
    let steps = setup.refused(ARCHIVE, NAME_TAKEN);

    let (exit, refusal) = setup.take(&steps[0], ARCHIVE, &[]);

    assert_eq!(exit, 1, "{refusal}");
    assert_eq!(refusal["code"], RESTORE_NAME_TAKEN, "{refusal}");
    let steps = self::steps(&refusal);
    assert_eq!(
        lines(&steps),
        [
            LOOK_AT_RESTORE,
            "mxv restore triage",
            "mxv remove triage",
            REMOVE_ARCHIVE
        ]
    );
    steps[1..].iter().for_each(for_a_person);
    setup.follow(&steps[2], ARCHIVE);
    setup.done(RESTORE);
    assert_eq!(setup.head(), commit);
}

#[test]
fn a_name_that_an_unfinished_older_archive_holds_is_freed_by_the_repair() {
    for (state, pinned) in [("retired", true), ("retired", false), ("retiring", true)] {
        let setup = Setup::new();
        setup.done(ARCHIVE);
        setup.mark(state);
        if !pinned {
            setup.delete_pin();
        }
        setup.done(&["new", "triage", "--repo", "app"]);

        let steps = setup.refused(ARCHIVE, NAME_TAKEN);

        assert_eq!(
            steps,
            [json!({"kind": "run", "call": "mxv repair triage"})],
            "{state}"
        );
        setup.follow(&steps[0], ARCHIVE);
    }
}

#[test]
fn a_checkout_that_changes_while_mxv_archives_it_is_archived_by_the_same_command() {
    let setup = Setup::new();
    // git writes a file into the checkout once, when mxv pins its commit.
    let late = setup.checkout().join("late.txt");
    let shim = setup.root().join("shim/git");
    write(
        &shim,
        &format!(
            "#!/bin/sh\nPATH={PATH}\ncase \" $* \" in *refs/mxv/archives/*) [ -e {late} ] || echo late > {late};; esac\nexec git \"$@\"\n",
            late = late.display()
        ),
    );
    make_executable(&shim);
    let path = format!("{}:{PATH}", shim.parent().unwrap().display());

    let (exit, refusal) = setup.run_with(ARCHIVE, &path);

    assert_eq!(exit, 1, "{refusal}");
    assert_eq!(refusal["code"], "mxv::archive::source_changed", "{refusal}");
    assert_eq!(
        steps(&refusal),
        [json!({"kind": "after", "repair": "look at what changed", "then": {"kind": "retry"}})]
    );
    setup.done(ARCHIVE);
    setup.done(RESTORE);
    assert_eq!(fs::read_to_string(late).unwrap(), "late\n");
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn an_archive_that_a_process_stops_goes_on_once_the_process_ended() {
    let setup = Setup::new();
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(setup.checkout())
        .spawn()
        .unwrap();
    let steps = setup.refused(ARCHIVE, "mxv::archive::in_use");
    child.kill().unwrap();
    child.wait().unwrap();

    assert_eq!(lines(&steps), ["retry"]);
    let (exit, document) = setup.take(&steps[0], ARCHIVE, &[]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn a_worktree_that_cannot_be_read_is_archived_after_the_repair_that_its_state_needs() {
    let setup = || Setup::of(Kind::Worktree);
    let retried = |setup: &Setup, steps: &[Value]| {
        assert_eq!(lines(steps), ["retry"]);
        let (exit, document) = setup.take(&steps[0], ARCHIVE, &[]);
        assert_eq!(exit, 0, "{steps:?}: {document}");
    };

    // The person moved the repository, and an empty directory may be there.
    for occupied in [false, true] {
        let moved = setup();
        let aside = moved.moved(&moved.source());
        if occupied {
            fs::create_dir(moved.source()).unwrap();
        }
        let steps = moved.refused(ARCHIVE, UNUSABLE);
        only_words(&steps);
        let expected = format!("put the repository {} back", moved.source().display());
        assert!(repair(&steps[0]).starts_with(&expected), "{steps:?}");
        drop(fs::remove_dir(moved.source()));
        fs::rename(aside, moved.source()).unwrap();
        retried(&moved, &steps);
    }

    // The `.git` file is gone or names another place, and the repository
    // lists the worktree.
    for wrong in [None, Some("gitdir: /nowhere\n")] {
        let broken = setup();
        let file = broken.checkout().join(".git");
        fs::remove_file(&file).unwrap();
        if let Some(text) = wrong {
            write(&file, text);
        }
        let steps = broken.refused(ARCHIVE, UNUSABLE);
        assert!(repair(&steps[0]).contains("worktree repair`"), "{steps:?}");
        run_git(&steps[0], "");
        retried(&broken, &steps);
    }

    // git has locked it.
    let locked = setup();
    let at = locked.checkout();
    git(
        &locked.source(),
        &["worktree", "lock", at.to_str().unwrap()],
    );
    let steps = locked.refused(ARCHIVE, UNUSABLE);
    run_git(&steps[0], "");
    retried(&locked, &steps);
}

/// Copies the directory `from` to `to`.
fn copy(from: &Path, to: &Path) {
    let status = std::process::Command::new("cp")
        .arg("-R")
        .args([from, to])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_worktree_that_no_known_command_repairs_gets_words_and_no_command() {
    // The repository does not list it, with its `.git` file and without, and
    // with its branch checked out in the repository.
    for (file, checked_out) in [(true, false), (false, false), (true, true)] {
        let setup = Setup::of(Kind::Worktree);
        let commit = setup.commit();
        let entry = setup.source().join(".git/worktrees/app");
        let (kept, git_file) = (setup.root().join("entry"), setup.checkout().join(".git"));
        copy(&entry, &kept);
        let text = fs::read_to_string(&git_file).unwrap();
        if !file {
            fs::remove_file(&git_file).unwrap();
        }
        fs::remove_dir_all(&entry).unwrap();
        if checked_out {
            git(&setup.source(), &["switch", "--quiet", "triage"]);
        }

        let steps = setup.refused(ARCHIVE, UNUSABLE);

        only_words(&steps);
        assert!(repair(&steps[0]).contains("does not list it"), "{steps:?}");
        if checked_out {
            git(&setup.source(), &["switch", "--quiet", "main"]);
        }
        copy(&kept, &entry);
        write(&git_file, &text);
        setup.follow(&steps[0], ARCHIVE);
        setup.done(RESTORE);
        assert_eq!(setup.head(), commit);
    }

    // The repository lists it, and the entry names no commit.
    let setup = Setup::of(Kind::Worktree);
    let head = setup.source().join(".git/worktrees/app/HEAD");
    let text = fs::read_to_string(&head).unwrap();
    fs::write(&head, "").unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    fs::write(&head, text).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_worktree_whose_directory_is_gone_gets_no_command_that_drops_its_commits() {
    // Only git's entry of the worktree names the commit of a detached HEAD,
    // and a renamed branch is not the one that the record names.
    for (detached, renamed) in [(false, false), (true, false), (false, true)] {
        let setup = Setup::of(Kind::Worktree);
        if detached {
            git(&setup.checkout(), &["switch", "--quiet", "--detach"]);
        }
        let commit = setup.commit();
        if renamed {
            git(&setup.checkout(), &["branch", "-m", "other"]);
        }
        let aside = setup.moved(&setup.checkout());

        let steps = setup.refused(ARCHIVE, UNUSABLE);

        only_words(&steps);
        assert_eq!(
            repair(&steps[0]),
            format!("put the directory {} back", setup.checkout().display())
        );
        fs::rename(aside, setup.checkout()).unwrap();
        setup.follow(&steps[0], ARCHIVE);
        setup.done(RESTORE);
        assert_eq!(setup.head(), commit);
    }
}

#[test]
fn a_locked_worktree_whose_directory_is_gone_keeps_its_lock_until_it_is_back() {
    let setup = Setup::of(Kind::Worktree);
    git(&setup.checkout(), &["switch", "--quiet", "--detach"]);
    let commit = setup.commit();
    let at = setup.checkout();
    git(&setup.source(), &["worktree", "lock", at.to_str().unwrap()]);
    let aside = setup.moved(&at);

    let gone = setup.refused(ARCHIVE, UNUSABLE);

    only_words(&gone);
    assert!(
        repair(&gone[0]).starts_with("put the directory "),
        "{gone:?}"
    );
    git(&setup.source(), &["worktree", "prune"]);
    fs::rename(aside, &at).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    run_git(&steps[0], "");
    setup.follow(&steps[0], ARCHIVE);
    setup.done(RESTORE);
    assert_eq!(setup.head(), commit);
}

#[test]
fn a_clone_whose_git_directory_is_somewhere_else_gets_a_text_of_its_own() {
    let setup = Setup::new();
    let git_dir = setup.checkout().join(".git");
    let aside = setup.moved(&git_dir);
    write(&git_dir, &format!("gitdir: {}\n", aside.display()));
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    assert!(
        repair(&steps[0]).starts_with("put the .git directory of the clone"),
        "{steps:?}"
    );
    assert!(!repair(&steps[0]).contains("does not list"), "{steps:?}");
    fs::remove_file(&git_dir).unwrap();
    fs::rename(aside, &git_dir).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_worktree_whose_repository_or_git_file_was_replaced_gets_the_old_one_back() {
    // Another clone is where the repository was.
    let setup = Setup::of(Kind::Worktree);
    let aside = setup.moved(&setup.source());
    git(&setup.root(), &["clone", "--quiet", "origin.git", "app"]);
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    assert!(
        repair(&steps[0]).starts_with("put back the repository that the worktree"),
        "{steps:?}"
    );
    fs::remove_dir_all(setup.source()).unwrap();
    fs::rename(aside, setup.source()).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    // `git init` made a repository over the worktree.
    let setup = Setup::of(Kind::Worktree);
    let git_file = setup.checkout().join(".git");
    let text = fs::read_to_string(&git_file).unwrap();
    fs::remove_file(&git_file).unwrap();
    git(&setup.checkout(), &["init", "--quiet"]);
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    assert!(
        repair(&steps[0]).starts_with("put the .git file of the worktree"),
        "{steps:?}"
    );
    fs::remove_dir_all(&git_file).unwrap();
    write(&git_file, &text);
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_worktree_with_a_submodule_says_what_its_deinitialisation_deletes() {
    let setup = Setup::of(Kind::Worktree);
    let origin = setup.root().join("origin.git");
    git(
        &setup.checkout(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            origin.to_str().unwrap(),
            "lib",
        ],
    );
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Add lib"]);
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    for part in ["push the commits", "ignored files", "deletes every file"] {
        assert!(repair(&steps[0]).contains(part), "{steps:?}");
    }
    git(
        &setup.checkout(),
        &["submodule", "--quiet", "deinit", "lib"],
    );
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_clone_that_cannot_be_read_is_archived_after_the_repair_that_its_state_needs() {
    // The `.git` directory is there, and git cannot read it.
    let setup = Setup::new();
    let head = setup.checkout().join(".git/HEAD");
    let text = fs::read_to_string(&head).unwrap();
    fs::write(&head, "").unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    assert!(repair(&steps[0]).contains("it is there"), "{steps:?}");
    fs::write(&head, text).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    for gone in [".git", ""] {
        let setup = Setup::new();
        let path = setup.checkout().join(gone);
        let aside = setup.moved(&path);
        let steps = setup.refused(ARCHIVE, UNUSABLE);
        assert_eq!(lines(&steps), ["retry"], "{steps:?}");
        assert!(repair(&steps[0]).starts_with("put the "), "{steps:?}");
        fs::rename(aside, path).unwrap();
        setup.follow(&steps[0], ARCHIVE);
    }
}

#[test]
fn a_checkout_of_either_kind_that_is_a_link_or_has_no_commit_is_archived_after_its_repair() {
    for kind in [Kind::Clone, Kind::Worktree] {
        let setup = Setup::of(kind);
        let aside = setup.moved(&setup.checkout());
        std::os::unix::fs::symlink(&aside, setup.checkout()).unwrap();
        let steps = setup.refused(ARCHIVE, UNUSABLE);
        assert!(repair(&steps[0]).contains("symbolic link"), "{steps:?}");
        fs::remove_file(setup.checkout()).unwrap();
        fs::rename(aside, setup.checkout()).unwrap();
        setup.follow(&steps[0], ARCHIVE);

        let setup = Setup::of(kind);
        git(
            &setup.checkout(),
            &["switch", "--quiet", "--orphan", "empty"],
        );
        let steps = setup.refused(ARCHIVE, UNUSABLE);
        only_words(&steps);
        git(&setup.checkout(), &["switch", "--quiet", "triage"]);
        setup.follow(&steps[0], ARCHIVE);
    }
}

#[test]
fn a_workspace_directory_that_an_archive_cannot_read_is_archived_after_its_repair() {
    use std::os::unix::fs::PermissionsExt as _;
    // The workspace's directory is a link.
    let setup = Setup::new();
    let aside = setup.moved(&setup.workspace());
    std::os::unix::fs::symlink(&aside, setup.workspace()).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    assert!(
        repair(&steps[0]).contains(setup.workspace().to_str().unwrap()),
        "{steps:?}"
    );
    fs::remove_file(setup.workspace()).unwrap();
    fs::rename(aside, setup.workspace()).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    // An entry cannot be read.
    let setup = Setup::new();
    let locked = setup.workspace().join("locked");
    write(&locked.join("file"), "x");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    assert!(repair(&steps[0]).contains("locked"), "{steps:?}");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    // The workspace manifest has a second name.
    let setup = Setup::new();
    let manifest = setup.workspace().join("mxv.toml");
    write(&manifest, "disposable = [\"cache/\"]\n");
    fs::hard_link(&manifest, setup.root().join("other.toml")).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    assert!(repair(&steps[0]).contains("put a copy"), "{steps:?}");
    let copy = setup.root().join("copy.toml");
    fs::copy(&manifest, &copy).unwrap();
    fs::rename(&copy, &manifest).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn an_archive_of_an_unfinished_checkout_names_the_add_that_finishes_it() {
    let setup = Setup::new();
    let docs = setup.root().join("docs");
    git(&setup.root(), &["clone", "--quiet", "origin.git", "docs"]);
    let shim = setup.root().join("shim/git");
    write(
        &shim,
        &format!(
            "#!/bin/sh\nfor word in \"$@\"; do [ \"$word\" = clone ] && kill -9 $PPID && exit 1; done\nPATH={PATH}\nexec git \"$@\"\n"
        ),
    );
    make_executable(&shim);
    let path = format!("{}:{PATH}", shim.parent().unwrap().display());
    let args = ["add", "-w", "triage", "--repo", "docs", "--as", "docs"];
    let command = Command::new(env!("CARGO_BIN_EXE_mxv")).args(args);
    let output = setup.with_variables(command, &path).output().unwrap();
    assert_eq!(output.status.code(), None, "{output:?}");

    let steps = setup.refused(ARCHIVE, UNUSABLE);

    let add = format!(
        "mxv add --workspace triage --repo {} --as docs",
        docs.display()
    );
    assert_eq!(steps, [json!({"kind": "run", "call": add})]);
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_lost_mirror_comes_back_with_a_new_workspace_of_the_repository() {
    for moved in [false, true] {
        let setup = Setup::new();
        let commit = setup.commit();
        fs::remove_dir_all(setup.mirrors()).unwrap();
        let repo = if moved {
            fs::rename(setup.source(), setup.root().join("elsewhere")).unwrap();
            "<PATH|ORIGIN>".to_owned()
        } else {
            setup.source().display().to_string()
        };

        let steps = setup.refused(ARCHIVE, "mxv::archive::mirror_missing");

        assert_eq!(
            lines(&steps),
            [
                "retry",
                format!("mxv new <NAME> --repo {repo} --no-sweep").as_str()
            ]
        );
        let values = [("<NAME>", "other"), ("<PATH|ORIGIN>", "elsewhere")];
        let (exit, document) = setup.take(&steps[1], ARCHIVE, &values);
        assert_eq!(exit, 0, "{document}");
        setup.done(ARCHIVE);
        setup.done(&["remove", "other", "--yes"]);
        setup.done(RESTORE);
        assert_eq!(setup.head(), commit);
    }
}

#[test]
fn a_mirror_that_the_repository_no_longer_names_is_made_from_the_clones_own_origin() {
    let setup = Setup {
        dir: tempfile::tempdir().unwrap(),
    };
    let source = repository(&setup.root());
    let origin = format!("file://{}", setup.root().join("origin.git").display());
    git(&source, &["remote", "set-url", "origin", &origin]);
    setup.done(&["new", "triage", "--repo", "app"]);
    git(
        &source,
        &["remote", "set-url", "origin", "https://example.invalid/a/b"],
    );
    fs::remove_dir_all(setup.mirrors()).unwrap();

    let steps = setup.refused(ARCHIVE, "mxv::archive::mirror_missing");

    assert_eq!(
        line(&steps[1]),
        format!("mxv new <NAME> --repo {origin} --no-sweep")
    );
    let (exit, document) = setup.take(&steps[1], ARCHIVE, &[("<NAME>", "other")]);
    assert_eq!(exit, 0, "{document}");
    setup.done(ARCHIVE);
}

#[test]
fn a_mirror_that_was_moved_is_put_back() {
    let setup = Setup::new();
    let aside = setup.moved(&setup.mirrors());
    let steps = setup.refused(ARCHIVE, "mxv::archive::mirror_missing");
    fs::rename(aside, setup.mirrors()).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn an_archive_with_too_many_files_goes_on_once_some_are_gone() {
    for ignored in [false, true] {
        let setup = Setup::new();
        let many = if ignored {
            write(&setup.checkout().join(".git/info/exclude"), "many/\n");
            setup.checkout().join("many")
        } else {
            setup.workspace().join("many")
        };
        for index in 0..12_000 {
            write(&many.join(format!("file-{index:05}.txt")), "x");
        }
        let steps = setup.refused(ARCHIVE, "mxv::archive::record_too_large");
        assert_eq!(
            repair(&steps[0]),
            "move some of the workspace's extra or ignored files out of it"
        );
        setup.moved(&many);
        setup.follow(&steps[0], ARCHIVE);
    }
}

/// Leaves a merge paused in the checkout of `setup`.
fn pause_merge(setup: &Setup) {
    let checkout = setup.checkout();
    for (branch, text) in [("one", "1\n"), ("two", "2\n")] {
        git(&checkout, &["switch", "--quiet", "-c", branch, "triage"]);
        write(&checkout.join("file"), text);
        git(&checkout, &["add", "file"]);
        git(&checkout, &["commit", "--quiet", "-m", branch]);
    }
    let merge = std::process::Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args(["merge", "--quiet", "one"])
        .envs(GIT_ENV.iter().copied())
        .output()
        .unwrap();
    assert!(!merge.status.success(), "{merge:?}");
}

#[test]
fn work_that_an_archive_cannot_keep_is_finished_first_or_lost_by_name() {
    let unkeepable = "mxv::archive::unkeepable";
    let setup = Setup::new();
    let results = declare_results(&setup);
    pause_merge(&setup);
    let (_, refusal) = setup.run(ARCHIVE);
    let item = refusal["fields"]["items"][0].as_str().unwrap();
    let message = refusal["message"].as_str().unwrap();
    assert!(
        message.contains("An archive with --force also deletes app: test-results/"),
        "{message}"
    );
    let steps = setup.refused(ARCHIVE, unkeepable);
    assert_eq!(
        lines(&steps),
        ["retry", "mxv archive --workspace triage --force"]
    );
    for_a_person(&steps[1]);
    assert!(repair(&steps[1]).contains("deletes app: test-results/"));
    let abort = item.split('`').nth(3).unwrap();
    let words: Vec<&str> = abort.split(' ').skip(1).collect();
    git(Path::new("/"), &words);
    setup.moved(&results);
    setup.follow(&steps[0], ARCHIVE);

    let setup = Setup::new();
    pause_merge(&setup);
    for (given, kept) in [
        (&["--dry-run"][..], " --dry-run"),
        (&["--delete-volumes", "--yes"], " --delete-volumes"),
    ] {
        let args = [&["archive", "-w", "triage"][..], given].concat();
        let steps = setup.refused(&args, unkeepable);
        assert_eq!(
            line(steps.last().unwrap()),
            format!("mxv archive --workspace triage --force{kept}")
        );
    }
    let steps = setup.refused(ARCHIVE, unkeepable);
    setup.follow(&steps[1], ARCHIVE);
}

#[test]
fn a_paused_merge_whose_resolution_is_staged_is_finished_and_not_aborted() {
    let setup = Setup::new();
    pause_merge(&setup);
    write(&setup.checkout().join("file"), "resolved\n");
    git(&setup.checkout(), &["add", "file"]);
    let (_, refusal) = setup.run(ARCHIVE);
    let item = refusal["fields"]["items"][0].as_str().unwrap();
    let (finish, abort) = item
        .split_once(" Only a person decides to abort it")
        .unwrap();
    assert!(!finish.contains("abort"), "{item}");
    assert!(abort.contains("drops the conflict resolutions"), "{item}");
    let steps = steps(&refusal);
    let first = repair(&steps[0]);
    assert!(
        first.contains("abort, discard or delete nothing without asking a person"),
        "{first}"
    );

    let commit = finish.split('`').nth(1).unwrap();
    let words: Vec<&str> = commit.split(' ').skip(1).chain(["--no-edit"]).collect();
    git(Path::new("/"), &words);
    setup.follow(&steps[0], ARCHIVE);
    setup.done(RESTORE);
    assert_eq!(
        fs::read_to_string(setup.checkout().join("file")).unwrap(),
        "resolved\n"
    );
}

#[test]
fn an_archive_that_cannot_be_finished_is_moved_aside_by_the_repair() {
    for pins_gone in [true, false] {
        let setup = Setup::new();
        setup.done(ARCHIVE);
        let code = if pins_gone {
            setup.mark("retired");
            setup.delete_pin();
            "mxv::archive::pins_gone"
        } else {
            setup.mark("retiring");
            "mxv::archive::workspace_removed"
        };

        let steps = setup.refused(ARCHIVE, code);

        assert_eq!(steps, [json!({"kind": "run", "call": "mxv repair triage"})]);
        for caller in [RESTORE, REMOVE] {
            let (_, refusal) = setup.run(caller);
            assert_eq!(self::steps(&refusal), steps, "{caller:?}: {refusal}");
        }
        let (exit, document) = setup.take(&steps[0], ARCHIVE, &[]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["state"], "moved_aside", "{document}");
        setup.done(&["list", "--archived"]);
        setup.done(REMOVE);
    }
}

#[test]
fn an_archive_whose_mirrors_or_repository_were_moved_is_finished_once_they_are_back() {
    for kind in [Kind::Clone, Kind::Worktree] {
        let setup = Setup::of(kind);
        let holder = match kind {
            Kind::Clone => setup.mirrors(),
            Kind::Worktree => setup.source(),
        };
        let commit = setup.commit();
        setup.done(ARCHIVE);
        setup.mark("retired");
        let aside = setup.moved(&holder);

        let steps = setup.refused(ARCHIVE, "mxv::archive::pins_gone");
        assert_eq!(lines(&steps), ["retry", "mxv repair triage"]);
        assert!(repair(&steps[1]).contains("no restore brings it back"));
        let unfinished = setup.refused(RESTORE, "mxv::restore::unfinished");
        assert_eq!(lines(&unfinished), ["mxv repair triage"]);
        assert!(repair(&unfinished[0]).starts_with("put "), "{unfinished:?}");

        fs::rename(aside, &holder).unwrap();
        let (exit, document) = setup.take(&unfinished[0], RESTORE, &[]);
        assert_eq!(exit, 0, "{document}");
        assert!(setup.archive_record().exists());
        setup.follow(&steps[0], ARCHIVE);
        setup.done(RESTORE);
        assert_eq!(setup.head(), commit);
    }
}

#[test]
fn a_rename_that_stopped_is_finished_by_the_repair_of_either_name() {
    let setup = Setup::new();
    setup.done(ARCHIVE);
    setup.mark("retired");
    let mut record = read_json(&setup.archive_record());
    let days = i64::try_from(record["time"].as_u64().unwrap() / 86_400).unwrap();
    let (year, month, day) = multiverse::phase::calendar::civil_from_days(days);
    let dated = format!("triage-{year:04}-{month:02}-{day:02}");
    let path = setup.workspace().with_file_name(&dated);
    record["name"] = dated.clone().into();
    record["path"] = path.display().to_string().into();
    record["checkouts"][0]["path"] = path.join("app").display().to_string().into();
    let copy = setup.root().join("state/mxv/archives").join(&dated);
    write(&copy.join("archive.json"), &record.to_string());
    let code = "mxv::archive::rename_unfinished";

    let steps = setup.refused(&["archive", "-w", &dated, "--yes"], code);
    assert_eq!(line(&steps[0]), format!("mxv repair {dated}"));
    let steps = setup.refused(ARCHIVE, code);
    assert_eq!(line(&steps[0]), "mxv repair triage");

    let (exit, document) = setup.take(&steps[0], ARCHIVE, &[]);
    assert_eq!(exit, 0, "{document}");
    setup.done(&["restore", &dated, "--yes"]);
}

#[test]
fn a_restore_and_a_removal_of_an_unfinished_archive_go_on_after_the_command_that_finishes_it() {
    for (caller, code) in [
        (RESTORE, "mxv::restore::unfinished"),
        (REMOVE, "mxv::archive::unfinished"),
    ] {
        // Every checkout is retired, and the workspace's record is gone.
        let setup = Setup::new();
        setup.done(ARCHIVE);
        setup.mark("retired");
        let steps = setup.refused(caller, code);
        assert_eq!(lines(&steps), ["mxv archive --workspace triage"]);
        setup.follow(&steps[0], caller);

        // The checkout is retired, and the workspace's record is there.
        let setup = Setup::new();
        let mut live = read_json(&setup.record());
        setup.done(ARCHIVE);
        setup.mark("retiring");
        let archive = read_json(&setup.archive_record());
        live["state"] = json!({"retiring": {"archive": archive["id"]}});
        write(&setup.record(), &live.to_string());
        let steps = setup.refused(caller, code);
        assert_eq!(lines(&steps), ["mxv archive --workspace triage"]);
        setup.follow(&steps[0], caller);

        // A newer workspace has the name.
        for state in ["retired", "retiring"] {
            let setup = Setup::new();
            setup.done(ARCHIVE);
            setup.mark(state);
            setup.done(&["new", "triage", "--repo", "app"]);
            let steps = setup.refused(caller, code);
            assert_eq!(lines(&steps), ["mxv repair triage"]);
            setup.follow(&steps[0], caller);
        }
    }
}

#[test]
fn an_archive_that_stopped_before_it_deleted_a_checkout_is_abandoned_only_by_a_person() {
    for (caller, code) in [
        (RESTORE, "mxv::restore::unfinished"),
        (REMOVE, "mxv::archive::unfinished"),
    ] {
        for emptied in [false, true] {
            let setup = Setup::new();
            write(&setup.checkout().join(".git/info/exclude"), ".env\n");
            write(&setup.checkout().join(".env"), "SECRET=1\n");
            setup.commit();
            setup.stop_restore_before_its_deletion();
            setup.mark("retiring");
            let archive = read_json(&setup.archive_record());
            let mut live = read_json(&setup.record());
            live["state"] = json!({"retiring": {"archive": archive["id"]}});
            write(&setup.record(), &live.to_string());
            if emptied {
                // Only the archive holds the commit and `.env` now.
                fs::remove_dir_all(setup.checkout()).unwrap();
                fs::create_dir(setup.checkout()).unwrap();
            }

            let steps = setup.refused(caller, code);

            assert_eq!(
                lines(&steps),
                ["mxv repair triage --dry-run", "mxv repair triage"]
            );
            setup.looks(&steps[0]);
            for_a_person(&steps[1]);
            let check = repair(&steps[1]);
            for part in ["every commit and file", "record", "pins", "ignored files"] {
                assert!(check.contains(part), "{check}");
            }
            if !emptied {
                setup.follow(&steps[1], caller);
                assert!(setup.checkout().join(".env").exists());
            }
        }
    }
}

/// Declares `test-results/` disposable in the repository's own `mxv.toml`,
/// and writes a report there.
fn declare_results(setup: &Setup) -> PathBuf {
    let checkout = setup.checkout();
    write(&checkout.join(".git/info/exclude"), "test-results/\n");
    write(
        &checkout.join("mxv.toml"),
        "disposable = [\"test-results/\"]\n",
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Declare"]);
    let results = checkout.join("test-results");
    write(&results.join("report.html"), "ok\n");
    results
}

#[test]
fn an_archive_that_a_declared_path_stops_goes_on_from_a_shell_that_stands_in_the_workspace() {
    let code = "mxv::archive::manifest_disposable";
    let setup = Setup::new();
    let results = declare_results(&setup);
    // The shell of the caller stands in the workspace, so `mxv clean` skips
    // the workspace and reports that it frees nothing.
    let script = |script: &str| {
        let words = [
            "-c".to_owned(),
            script.replace("mxv", env!("CARGO_BIN_EXE_mxv")),
        ];
        let command = setup.with_variables(Command::new("sh").args(words), PATH);
        let output = command.current_dir(setup.checkout()).output().unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let cleaned = script("mxv clean triage --disposable --idle 0s --yes --json; true");
    assert!(cleaned.contains("\"state\":\"kept\""), "{cleaned}");
    assert!(results.exists());

    let steps = setup.refused(ARCHIVE, code);

    assert_eq!(
        lines(&steps),
        [
            "retry",
            "mxv clean triage --disposable --idle 0s",
            "mxv archive --workspace triage",
            "mxv archive --workspace triage --force",
        ]
    );
    for step in &steps[1..] {
        for_a_person(step);
        assert!(repair(step).contains("app: test-results/"), "{step}");
    }
    let saved = setup.root().join("saved");
    let archived = script(&format!(
        "mv test-results {}; mxv archive -w triage --yes; true",
        saved.display()
    ));
    assert!(archived.contains("archived the workspace"), "{archived}");
    assert_eq!(
        fs::read_to_string(saved.join("report.html")).unwrap(),
        "ok\n"
    );
}

#[test]
fn each_later_step_of_an_archive_that_a_declared_path_stops_ends_in_an_archive() {
    for step in 1..=3 {
        let setup = Setup::new();
        let results = declare_results(&setup);
        let steps = setup.refused(ARCHIVE, "mxv::archive::manifest_disposable");
        if step == 1 {
            let check = repair(&steps[1]);
            assert!(check.contains("skips a workspace in use"), "{check}");
            assert!(
                check.contains("every other disposable directory"),
                "{check}"
            );
            assert!(check.contains("the archive still follows"), "{check}");
        }
        setup.follow(&steps[step], ARCHIVE);
        assert!(!results.exists());
        assert!(!setup.workspace().exists());
    }
    let setup = Setup::new();
    declare_results(&setup);
    let args = [ARCHIVE, &["--delete-volumes"]].concat();
    let steps = setup.refused(&args, "mxv::archive::manifest_disposable");
    assert_eq!(
        lines(&steps),
        [
            "mxv archive --workspace triage --delete-volumes --dry-run",
            "mxv clean triage --disposable --idle 0s",
            "mxv archive --workspace triage --delete-volumes",
            "mxv archive --workspace triage --force --delete-volumes",
        ]
    );
}

#[test]
fn a_restore_whose_mirror_is_gone_says_first_to_put_it_back() {
    let code = "mxv::restore::mirror_missing";
    let setup = Setup::new();
    setup.done(ARCHIVE);
    fs::remove_dir_all(setup.mirrors()).unwrap();
    for (given, expected) in [
        (
            &[][..],
            &["retry", "mxv restore triage --from-origin", REMOVE_ARCHIVE][..],
        ),
        (
            &["--dry-run"],
            &[
                "retry",
                "mxv restore triage --from-origin --dry-run",
                REMOVE_ARCHIVE,
            ],
        ),
        (
            &["--force", "--yes"],
            &[
                "mxv restore triage --force --dry-run",
                "mxv restore triage --force",
                "mxv restore triage --force --from-origin",
                REMOVE_ARCHIVE,
            ],
        ),
    ] {
        let args = [&["restore", "triage"][..], given].concat();
        let steps = setup.refused(&args, code);
        assert_eq!(lines(&steps), expected);
        assert!(repair(&steps[0]).starts_with("put each mirror"));
    }
    let steps = setup.refused(RESTORE, code);
    for_a_person(&steps[1]);
    setup.follow(&steps[1], RESTORE);
}

#[test]
fn a_restore_whose_mirror_holds_the_only_commit_keeps_it_once_the_mirror_is_back() {
    // Origin lacked the commit when mxv archived it, or lost it since.
    for (pushed, back) in [(false, true), (false, false), (true, true), (true, false)] {
        let setup = Setup::new();
        let commit = setup.commit();
        if pushed {
            git(
                &setup.checkout(),
                &["push", "--quiet", "origin", "HEAD:refs/heads/triage"],
            );
        }
        setup.done(ARCHIVE);
        let aside = setup.moved(&setup.mirrors());
        if pushed {
            let origin = setup.root().join("origin.git");
            git(&origin, &["update-ref", "-d", "refs/heads/triage"]);
            git(&origin, &["gc", "--quiet", "--prune=now"]);
        }

        let steps = setup.refused(RESTORE, "mxv::restore::mirror_missing");

        assert_eq!(
            lines(&steps),
            ["retry", "mxv restore triage --from-origin", REMOVE_ARCHIVE]
        );
        for_a_person(&steps[1]);
        let check = repair(&steps[1]);
        assert!(check.contains("each commit that origin no longer holds"));
        assert!(check.contains("deletes the archive"), "{check}");
        if back {
            fs::rename(aside, setup.mirrors()).unwrap();
        }
        setup.follow(&steps[usize::from(!back)], RESTORE);
        assert_eq!(setup.head() == commit, back);
    }
}

#[test]
fn a_restore_goes_on_once_nothing_is_in_the_place_of_the_directory() {
    let setup = Setup::new();
    setup.done(ARCHIVE);
    write(&setup.workspace().join("notes.txt"), "mine\n");
    let steps = setup.refused(RESTORE, RESTORE_NAME_TAKEN);
    let expected = format!("move {} out of the way", setup.workspace().display());
    assert_eq!(
        steps,
        [json!({"kind": "after", "repair": expected, "then": {"kind": "retry"}})]
    );
    let aside = setup.moved(&setup.workspace());
    setup.follow(&steps[0], RESTORE);
    assert!(aside.join("notes.txt").exists());
}

#[test]
fn a_restore_beside_a_newer_workspace_names_the_removal_of_either_and_what_it_deletes() {
    let setup = Setup::new();
    let commit = setup.commit();
    setup.done(ARCHIVE);
    setup.done(&["new", "triage", "--repo", "app"]);

    let steps = setup.refused(RESTORE, RESTORE_NAME_TAKEN);

    assert_eq!(
        lines(&steps),
        [
            "mxv remove triage --dry-run",
            "mxv remove triage",
            REMOVE_ARCHIVE
        ]
    );
    setup.looks(&steps[0]);
    steps[1..].iter().for_each(for_a_person);
    assert!(repair(&steps[1]).contains("and keeps the archive"));
    setup.follow(&steps[1], RESTORE);
    assert_eq!(setup.head(), commit);
}

#[test]
fn a_restored_workspace_whose_directory_is_gone_is_whole_again_once_it_is_back() {
    let setup = Setup::new();
    setup.stop_restore_before_its_deletion();
    let aside = setup.moved(&setup.workspace());
    let steps = setup.refused(RESTORE, RESTORE_NAME_TAKEN);
    let expected = format!("put the directory {} back", setup.workspace().display());
    assert!(repair(&steps[0]).starts_with(&expected), "{steps:?}");
    fs::rename(aside, setup.workspace()).unwrap();
    setup.looks(&steps[0]);
    setup.follow(&steps[1], RESTORE);
    setup.done(ARCHIVE);
}

#[test]
fn a_restore_whose_branch_moved_goes_on_after_a_rename_that_keeps_its_commits() {
    for checked_out in [false, true] {
        let setup = Setup::of(Kind::Worktree);
        let commit = setup.commit();
        setup.done(ARCHIVE);
        let source = setup.source();
        git(&source, &["switch", "--quiet", "triage"]);
        git(
            &source,
            &["commit", "--quiet", "--allow-empty", "-m", "Newer"],
        );
        let newer = git(&source, &["rev-parse", "HEAD"]);
        if !checked_out {
            git(&source, &["switch", "--quiet", "main"]);
        }

        let steps = setup.refused(RESTORE, "mxv::restore::branch_moved");

        assert_eq!(lines(&steps), ["retry"]);
        run_git(&steps[0], "newer");
        setup.follow(&steps[0], RESTORE);
        assert_eq!(setup.head(), commit);
        assert_eq!(git(&source, &["rev-parse", "newer"]), newer);
    }
}

#[test]
fn a_restore_whose_commit_is_gone_goes_on_once_the_repository_holds_it() {
    let code = "mxv::restore::commit_missing";
    for back in [true, false] {
        let setup = Setup::of(Kind::Worktree);
        let commit = setup.commit();
        setup.done(ARCHIVE);
        let source = setup.source();
        git(
            &setup.root(),
            &["clone", "--quiet", "--mirror", "app", "copy"],
        );
        setup.delete_pin();
        git(&source, &["branch", "--quiet", "-D", "triage"]);
        git(&source, &["reflog", "expire", "--expire=now", "--all"]);
        git(&source, &["gc", "--quiet", "--prune=now"]);

        let steps = setup.refused(RESTORE, code);

        assert_eq!(lines(&steps), ["retry", REMOVE_ARCHIVE]);
        if back {
            run_git(&steps[0], setup.root().join("copy").to_str().unwrap());
            setup.follow(&steps[0], RESTORE);
            assert_eq!(setup.head(), commit);
        } else {
            setup.follow(&steps[1], REMOVE);
        }
    }

    // A clone without an origin, whose mirror held the only commit.
    let setup = Setup::new();
    git(&setup.checkout(), &["remote", "remove", "origin"]);
    let commit = setup.commit();
    setup.done(ARCHIVE);
    let aside = setup.moved(&setup.mirrors());
    let steps = setup.refused(RESTORE, code);
    assert!(
        repair(&steps[0]).starts_with("put the mirror "),
        "{steps:?}"
    );
    fs::rename(aside, setup.mirrors()).unwrap();
    setup.follow(&steps[0], RESTORE);
    assert_eq!(setup.head(), commit);
}

#[test]
fn a_restore_whose_archived_file_changed_names_the_file_to_put_back() {
    let code = "mxv::restore::root_file_changed";
    for (file, copy) in [("mxv.toml", "manifest"), ("notes.txt", "root/notes.txt")] {
        let setup = Setup::new();
        let text = "disposable = [\"cache/\"]\n";
        write(&setup.workspace().join(file), text);
        setup.done(ARCHIVE);
        let copy = setup.archive_record().with_file_name("").join(copy);
        write(&copy, "changed\n");

        let steps = setup.refused(RESTORE, code);

        assert_eq!(lines(&steps), ["retry", REMOVE_ARCHIVE]);
        assert_eq!(
            repair(&steps[0]),
            format!("put the archive's file {} back as it was", copy.display())
        );
        write(&copy, text);
        setup.follow(&steps[0], RESTORE);
    }
}

#[test]
fn a_restore_whose_ignored_files_are_damaged_says_first_to_put_their_tar_back() {
    for back in [true, false] {
        let setup = Setup::new();
        write(&setup.checkout().join(".git/info/exclude"), ".env\n");
        write(&setup.checkout().join(".env"), "SECRET=1\n");
        setup.done(ARCHIVE);
        let id = read_json(&setup.archive_record())["id"].clone();
        let data = setup.root().join("data/mxv/archives");
        let dir = data.join(id.as_str().unwrap());
        let aside = setup.moved(&dir);

        let steps = setup.refused(RESTORE, "mxv::restore::ignored_damaged");

        assert_eq!(lines(&steps), ["retry", "mxv restore triage --force"]);
        assert_eq!(
            repair(&steps[0]),
            format!(
                "put the archive's file {} back as it was",
                dir.join("ignored.tar").display()
            )
        );
        for_a_person(&steps[1]);
        assert!(repair(&steps[1]).contains("the workspace comes back without them"));
        if back {
            fs::rename(aside, &dir).unwrap();
        }
        setup.follow(&steps[usize::from(!back)], RESTORE);
        assert_eq!(setup.checkout().join(".env").exists(), back);
    }
}

#[test]
fn a_restore_whose_new_checkout_already_holds_a_file_goes_on_once_nothing_writes_it() {
    let setup = Setup::new();
    write(&setup.checkout().join(".git/info/exclude"), ".env\n");
    write(&setup.checkout().join(".env"), "SECRET=1\n");
    setup.done(ARCHIVE);
    // git runs this hook after each checkout that it makes.
    let hook = setup.root().join("hooks/post-checkout");
    write(&hook, "#!/bin/sh\necho hook > .env\n");
    make_executable(&hook);
    let config = setup.root().join("gitconfig");
    let hooks = hook.parent().unwrap().display().to_string();
    write(&config, &format!("[core]\n\thooksPath = {hooks}\n"));
    let command = Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(RESTORE)
        .arg("--json");
    let output = setup
        .with_variables(command, PATH)
        .env("GIT_CONFIG_GLOBAL", &config)
        .output()
        .unwrap();
    let refusal: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(refusal["code"], "mxv::restore::ignored_taken", "{refusal}");
    let steps = steps(&refusal);
    assert_eq!(lines(&steps), ["retry"]);
    setup.follow(&steps[0], RESTORE);
    assert_eq!(
        fs::read_to_string(setup.checkout().join(".env")).unwrap(),
        "SECRET=1\n"
    );
}

#[test]
fn a_restore_whose_record_holds_a_refused_origin_goes_on_once_the_record_has_another() {
    let setup = Setup::new();
    let commit = setup.commit();
    setup.done(ARCHIVE);
    let path = setup.archive_record();
    let whole = fs::read_to_string(&path).unwrap();
    let mut record = read_json(&path);
    record["checkouts"][0]["origin"] = "https://example.invalid/acme/app?x=1".into();
    write(&path, &record.to_string());

    let steps = setup.refused(RESTORE, "mxv::archive::origin_refused");

    assert_eq!(
        lines(&steps),
        ["retry", "mxv new <NAME> --repo <PATH|ORIGIN> --no-sweep"]
    );
    assert_eq!(
        repair(&steps[0]),
        format!(
            "change the origin of the clone app in the archive's record {} to a URL without the query and fragment",
            path.display()
        )
    );
    let values = [("<NAME>", "other"), ("<PATH|ORIGIN>", "app")];
    let (exit, document) = setup.take(&steps[1], RESTORE, &values);
    assert_eq!(exit, 0, "{document}");
    assert!(path.exists());
    write(&path, &whole);
    setup.follow(&steps[0], RESTORE);
    assert_eq!(setup.head(), commit);
}
