//! End-to-end tests of the three passes of `mxv clean --all` (repair,
//! disposable directories, archive) and of the disk need of
//! `mxv reclaim`. Each test builds a repository in a temporary directory
//! and runs the built `mxv` binary with its own state directory, a fake
//! `board` program and a `git` wrapper that logs each call, on its `PATH`.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "clean_all/expire.rs"]
mod expire;
#[path = "support/grants.rs"]
mod grants;
#[path = "clean_all/matches_its_run.rs"]
mod matches_its_run;
#[path = "support/git.rs"]
mod support;

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};

/// The workspace id of a removed workspace whose service data stays.
const REMOVED: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person, a build or a stopped command would leave"
    )]
    fs::write(path, text).unwrap();
}

/// Writes a file of `bytes` bytes, as a build would.
fn write_bytes(path: &Path, bytes: usize) {
    write(path, &"x".repeat(bytes));
}

/// Writes the executable program `name` into `bin` with the shell script
/// `script`.
fn program(bin: &Path, name: &str, script: &str) {
    let path = bin.join(name);
    write(&path, script);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Waits for `wait`, so that a workspace that nothing touches meanwhile
/// becomes idle for an `archive_idle` shorter than `wait`.
fn wait(wait: Duration) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test lets real time pass, because the idle rule reads real file times"
    )]
    std::thread::sleep(wait);
}

/// The fetch of the merged check.
const MERGED_CHECK_FETCH: &str = "fetch --porcelain --verbose --no-recurse-submodules origin";

/// A temporary directory with the repository `app`, its bare `origin`, a
/// workspace root, the XDG directories and a `bin` directory first on the
/// `PATH`.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let clone = repository(&setup.root());
        write(&clone.join(".git/info/exclude"), ".env\ntarget/\n");
        let bin = setup.root().join("bin");
        let log = setup.root().join("board.log");
        program(
            &bin,
            "board",
            &format!("#!/bin/sh\necho \"$@\" >> {}\n", log.display()),
        );
        let calls = setup.root().join("git.log");
        program(
            &bin,
            "git",
            &format!(
                "#!/bin/sh\necho \"$@\" >> {}\nPATH={PATH}\nexec git \"$@\"\n",
                calls.display()
            ),
        );
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Returns the variables of each run of `mxv`.
    fn variables(&self) -> Vec<(String, String)> {
        let at = |name: &str| self.root().join(name).display().to_string();
        let mut variables: Vec<(String, String)> = GIT_ENV
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        variables.extend(
            [
                ("PATH", format!("{}:{PATH}", at("bin"))),
                ("HOME", at("home")),
                ("MXV_ROOT", at("mxv")),
                ("XDG_CONFIG_HOME", at("config")),
                ("XDG_STATE_HOME", at("state")),
                ("XDG_DATA_HOME", at("data")),
                ("XDG_CACHE_HOME", at("cache")),
            ]
            .map(|(name, value)| (name.to_owned(), value)),
        );
        variables
    }

    fn command(&self, args: &[&str]) -> Command {
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables())
    }

    /// Runs `mxv` with `args` in a terminal that `script` makes, answers
    /// no to its question, and returns what the terminal showed up to the
    /// end of the question.
    fn question(&self, args: &[&str]) -> String {
        let (question, _) = self.answered("n", args, &[]);
        question
    }

    /// Runs `mxv` with `args` and the variables `extra` in a terminal that
    /// `script` makes, answers `answer` to its question, and returns what the
    /// terminal showed up to the end of the question, and after it.
    fn answered(&self, answer: &str, args: &[&str], extra: &[(&str, &Path)]) -> (String, String) {
        self.answered_after(answer, args, extra, || ())
    }

    /// Runs `mxv` as [`Setup::answered`] does, and calls `meanwhile` while the
    /// question waits for its answer.
    fn answered_after(
        &self,
        answer: &str,
        args: &[&str],
        extra: &[(&str, &Path)],
        meanwhile: impl FnOnce(),
    ) -> (String, String) {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv")];
        words.extend(args);
        let line = words.join(" ");
        let script: Vec<&str> = if cfg!(target_os = "macos") {
            ["-q", "/dev/null"].into_iter().chain(words).collect()
        } else {
            vec!["-q", "-c", line.as_str(), "/dev/null"]
        };
        let mut child = std::process::Command::new("script")
            .args(script)
            .env_clear()
            .envs(self.variables())
            .envs(extra.iter().copied())
            .current_dir(self.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut chunk = [0; 4096];
        while !String::from_utf8_lossy(&shown).contains("[y/N]") {
            let count = stdout.read(&mut chunk).unwrap();
            assert_ne!(
                count,
                0,
                "mxv ended before it asked: {}",
                String::from_utf8_lossy(&shown)
            );
            shown.extend_from_slice(&chunk[..count]);
        }
        meanwhile();
        writeln!(stdin, "{answer}").unwrap();
        // `script` ends the run when its input ends, so the input stays open
        // until the run printed everything.
        let mut rest = Vec::new();
        stdout.read_to_end(&mut rest).unwrap();
        drop(stdin);
        child.wait().unwrap();
        (
            String::from_utf8_lossy(&shown).into_owned(),
            String::from_utf8_lossy(&rest).into_owned(),
        )
    }

    /// Runs `mxv` with `args`, `--json` and `--full`, and returns the exit
    /// code and the JSON document. Before `mxv up` it grants what the
    /// units ask for, as a person at a terminal would.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        grants::before(&self.root().join("state/mxv"), args);
        let output = self
            .command(args)
            .args(["--json", "--full"])
            .output()
            .unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args` and returns the exit code and what it
    /// printed on both streams.
    fn text(&self, args: &[&str]) -> (i32, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    }

    /// Writes `text` as the config file.
    fn config(&self, text: &str) {
        write(&self.root().join("config/mxv/config.toml"), text);
    }

    fn workspace(&self, name: &str) -> PathBuf {
        self.root().join("mxv").join(name)
    }

    fn checkout(&self, name: &str) -> PathBuf {
        self.workspace(name).join("app")
    }

    /// Makes the workspace `name`, with `args` added to `mxv new`.
    fn created(&self, name: &str, args: &[&str]) -> PathBuf {
        let mut all = vec!["new", name, "--repo", "app", "--no-sweep"];
        all.extend_from_slice(args);
        let (exit, printed) = self.text(&all);
        assert_eq!(exit, 0, "{printed}");
        self.checkout(name)
    }

    /// Makes the workspace `name` with a commit of its own that origin's
    /// `main` holds, so `mxv sweep` counts it as merged.
    fn merged(&self, name: &str, args: &[&str]) {
        let checkout = self.created(name, args);
        write(&checkout.join(format!("{name}.md")), "text");
        git(&checkout, &["add", "."]);
        git(&checkout, &["commit", "--quiet", "-m", "Change"]);
        git(
            &checkout,
            &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
        );
    }

    /// Makes the workspace `name`, archives it, and marks its archive
    /// retired, as an archive that stopped after it deleted the
    /// workspace's record and before it finished leaves it.
    fn stopped_archive(&self, name: &str) {
        self.created(name, &[]);
        let (exit, document) = self.json(&["archive", "-w", name, "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let path = self
            .root()
            .join("state/mxv/archives")
            .join(name)
            .join("archive.json");
        let record = fs::read_to_string(&path)
            .unwrap()
            .replace("\"state\": \"archived\"", "\"state\": \"retired\"");
        write(&path, &record);
    }

    /// Returns the names of the live workspaces, leaving out each broken
    /// record that `mxv list` also lists.
    fn live(&self) -> Vec<String> {
        let (_, document) = self.json(&["list"]);
        document["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["problem"].as_str().is_none_or(str::is_empty))
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Returns the names of the archives, and fails when one is broken.
    fn archived(&self) -> Vec<String> {
        let (exit, document) = self.json(&["list", "--archived"]);
        assert_eq!(exit, 0, "{document}");
        names(&document)
    }

    /// Returns the arguments of each git call so far.
    fn git_calls(&self) -> String {
        fs::read_to_string(self.root().join("git.log")).unwrap_or_default()
    }
}

/// Returns the names of the rows of `document`.
fn names(document: &Value) -> Vec<String> {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Returns the row of `name` in `document`.
fn row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row {name}: {document}"))
}

/// Returns the reason of the row of `name` in `document`.
fn reason(document: &Value, name: &str) -> String {
    row(document, name)["reason"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn clean_all_runs_repair_then_disposable_then_archive() {
    let setup = Setup::new();
    setup.stopped_archive("old-api");
    let reading = setup.created("reading-list", &[]);
    write_bytes(&reading.join("target/debug/app"), 64 * 1024);
    setup.merged("fix-login", &[]);

    let (exit, document) = setup.json(&["clean", "--all", "--idle", "0s", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        names(&document),
        ["old-api", "reading-list", "fix-login"],
        "{document}"
    );
    assert_eq!(row(&document, "old-api")["state"], "finished");
    assert_eq!(row(&document, "reading-list")["state"], "cleaned");
    assert_eq!(row(&document, "fix-login")["state"], "archived");
    assert!(!reading.join("target").exists());
    assert_eq!(setup.live(), ["reading-list"]);
    assert_eq!(setup.archived(), ["fix-login", "old-api"]);
}

#[test]
fn clean_all_archives_a_merged_workspace_as_sweep_does() {
    let setup = Setup::new();
    let mount = format!("{}:/repos/app", setup.root().join("board").display());
    fs::create_dir_all(setup.root().join("board")).unwrap();
    setup.merged("fix-login", &["--board-mount", &mount]);
    setup.created("open", &[]);

    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    let merged = row(&document, "fix-login");
    assert_eq!(merged["state"], "archived", "{document}");
    assert!(
        merged["reason"]
            .as_str()
            .unwrap()
            .contains("merged into main"),
        "{document}"
    );
    assert_eq!(row(&document, "open")["state"], "kept", "{document}");
    assert!(!setup.workspace("fix-login").exists());
    assert_eq!(setup.live(), ["open"]);
    let log = fs::read_to_string(setup.root().join("board.log")).unwrap();
    assert!(log.contains("mount update /repos/app"), "{log}");
    assert!(
        setup.git_calls().contains(MERGED_CHECK_FETCH),
        "the merged check fetches origin"
    );
}

#[test]
fn a_git_that_reports_no_commits_makes_the_same_mirrors_and_archives() {
    let setup = Setup::new();
    let calls = setup.root().join("git.log");
    program(
        &setup.root().join("bin"),
        "git",
        &format!(
            r#"#!/bin/sh
echo "$@" >> {}
case " $* " in
*' --porcelain --'*) echo "error: unknown option \`porcelain'" >&2; exit 129 ;;
esac
PATH={PATH}
exec git "$@"
"#,
            calls.display()
        ),
    );
    setup.merged("fix-login", &[]);
    setup.merged("fix-logout", &[]);
    setup.created("open", &[]);
    let before = setup.git_calls().lines().count();

    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.live(), ["open"], "{document}");
    let calls = setup.git_calls();
    let count = |words: &str| {
        let calls = calls.lines().skip(before);
        calls.filter(|call| call.contains(words)).count()
    };
    assert_eq!(count("fetch --quiet --no-recurse-submodules origin"), 2);
    assert_eq!(count("--porcelain --"), 1, "mxv asks git once: {calls}");
}

#[test]
fn clean_all_archives_a_workspace_idle_longer_than_archive_idle_and_keeps_a_pinned_one() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\n");
    setup.created("triage", &[]);
    setup.created("pinned-one", &[]);
    let (exit, document) = setup.json(&["pin", "-w", "pinned-one"]);
    assert_eq!(exit, 0, "{document}");
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "triage")["state"], "archived", "{document}");
    let why = reason(&document, "triage");
    assert!(why.contains("longer than archive_idle (1s)"), "{why}");
    assert!(why.contains("volumes are kept"), "{why}");
    assert_eq!(row(&document, "pinned-one")["state"], "kept", "{document}");
    assert!(
        reason(&document, "pinned-one").contains("pinned"),
        "{document}"
    );
    assert_eq!(setup.live(), ["pinned-one"]);
    assert_eq!(setup.archived(), ["triage"]);
}

#[test]
fn archive_idle_of_0_archives_no_idle_workspace() {
    let setup = Setup::new();
    setup.config("archive_idle = \"0\"\nclean_idle = \"0s\"\n");
    setup.created("triage", &[]);
    wait(Duration::from_secs(1));

    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_ne!(row(&document, "triage")["state"], "archived", "{document}");
    assert_eq!(setup.live(), ["triage"]);
}

#[test]
fn clean_all_keeps_a_workspace_whose_archive_refuses_and_names_the_command() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\narchive_max_file = \"4B\"\n");
    let checkout = setup.created("spike", &[]);
    write(&checkout.join(".env"), "TOKEN=abc");
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "spike")["state"], "kept", "{document}");
    let why = reason(&document, "spike");
    assert!(why.contains("archive refuses"), "{why}");
    assert!(why.contains("over archive_max_file"), "{why}");
    assert!(
        why.contains("`mxv archive --workspace spike --dry-run`"),
        "{why}"
    );
    assert!(checkout.join(".env").is_file());
    assert_eq!(setup.live(), ["spike"]);
}

#[test]
fn clean_all_finishes_a_retiring_archive_and_leaves_service_data_of_removed_workspaces() {
    let setup = Setup::new();
    setup.stopped_archive("old-api");
    let run_files = setup.root().join("state/mxv/runs/ghost");
    write(&run_files.join("notes"), "left behind\n");
    let services = setup.root().join("data/mxv/services").join(REMOVED);
    write(&services.join("postgres/PG_VERSION"), "18\n");

    let (exit, printed) = setup.text(&["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{printed}");
    assert!(printed.contains("finished"), "{printed}");
    assert_eq!(setup.archived(), ["old-api"]);
    assert!(!run_files.exists(), "{printed}");
    assert!(services.join("postgres/PG_VERSION").is_file(), "{printed}");
    assert!(
        printed.contains("`mxv repair --orphans --dry-run` lists"),
        "{printed}"
    );
    assert!(
        printed.contains("service data of 1 removed workspace"),
        "{printed}"
    );
}

#[test]
fn clean_all_dry_run_changes_nothing_and_lists_every_pass() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\n");
    setup.stopped_archive("old-api");
    setup.merged("fix-login", &[]);
    setup.created("triage", &[]);
    wait(Duration::from_secs(2));
    let reading = setup.created("reading-list", &[]);
    write_bytes(&reading.join("target/debug/app"), 64 * 1024);
    let record = setup.root().join("state/mxv/archives/old-api/archive.json");
    let before = fs::read_to_string(&record).unwrap();

    let (exit, document) = setup.json(&["clean", "--all", "--idle", "0s", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["dry_run"], true);
    assert_eq!(row(&document, "old-api")["state"], "would_finish");
    assert!(
        reason(&document, "old-api").contains("`mxv archive --workspace old-api` finishes it"),
        "{document}"
    );
    assert_eq!(row(&document, "reading-list")["state"], "would_clean");
    assert_eq!(row(&document, "fix-login")["state"], "would_archive");
    assert_eq!(row(&document, "triage")["state"], "would_archive");
    assert_eq!(fs::read_to_string(&record).unwrap(), before);
    assert!(reading.join("target/debug/app").exists());
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, ["fix-login", "reading-list", "triage"]);
    // The first run took time, so reading-list changes again to stay
    // within archive_idle.
    write(&reading.join("notes.md"), "notes");
    let (_, printed) = setup.text(&["clean", "--all", "--idle", "0s", "--dry-run"]);
    assert!(printed.contains("mxv would free"), "{printed}");
    assert!(printed.contains("by archiving 2 workspaces"), "{printed}");
}

#[test]
fn reclaim_need_disk_stops_after_the_pass_that_meets_the_need_and_runs_no_fetch() {
    let setup = Setup::new();
    setup.config("clean_idle = \"0s\"\narchive_idle = \"1s\"\n");
    setup.merged("fix-login", &[]);
    let reading = setup.created("reading-list", &[]);
    write_bytes(&reading.join("target/debug/app"), 64 * 1024);
    let run_files = setup.root().join("state/mxv/runs/ghost");
    write_bytes(&run_files.join("notes"), 8 * 1024);
    wait(Duration::from_secs(2));
    let before = setup.git_calls().lines().count();

    let (exit, document) = setup.json(&["reclaim", "--need", "disk=4KiB"]);

    assert_eq!(exit, 0, "{document}");
    assert!(!run_files.exists(), "{document}");
    assert!(reading.join("target/debug/app").exists(), "{document}");
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, ["fix-login", "reading-list"]);

    let (exit, document) = setup.json(&["reclaim", "--need", "disk=16KiB"]);

    assert_eq!(exit, 0, "{document}");
    assert!(!reading.join("target").exists(), "{document}");
    assert_eq!(setup.live().len(), 2, "{document}");
    // Deleting target/ changed the checkout's directory, so the workspace
    // needs to stay untouched for archive_idle again.
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1GiB"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.live(), Vec::<String>::new(), "{document}");
    let calls: Vec<String> = setup
        .git_calls()
        .lines()
        .skip(before)
        .map(str::to_owned)
        .collect();
    // The archive's own fetches copy commits between this machine's mirrors
    // and checkouts.
    assert!(
        calls.iter().all(|call| !call.contains(MERGED_CHECK_FETCH)),
        "{calls:?}"
    );
}

#[test]
fn clean_over_limit_still_deletes_only_disposable_directories() {
    let setup = Setup::new();
    setup.config("max_disposable = \"1KiB\"\nclean_idle = \"0s\"\narchive_idle = \"1s\"\n");
    setup.stopped_archive("old-api");
    setup.merged("fix-login", &[]);
    let reading = setup.created("reading-list", &[]);
    write_bytes(&reading.join("target/debug/app"), 64 * 1024);
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "--over-limit", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "reading-list")["state"], "cleaned");
    assert!(!reading.join("target").exists());
    assert!(
        document["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["name"] != "old-api"),
        "{document}"
    );
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, ["fix-login", "reading-list"]);
    let (exit, document) = setup.json(&["list", "--archived"]);
    assert_eq!(exit, 1, "the stopped archive stays broken: {document}");
}

/// Waits until the file at `path` exists, or fails after a minute or when
/// `finished` says that the run that should write it ended.
fn wait_for_file(path: &Path, finished: impl Fn() -> bool) {
    for _ in 0..600 {
        if path.exists() {
            return;
        }
        assert!(
            !finished(),
            "the run ended before it wrote {}",
            path.display()
        );
        wait(Duration::from_millis(100));
    }
    panic!("{} never appeared", path.display());
}

#[test]
fn an_idle_archive_keeps_a_workspace_whose_unit_started_after_the_recheck() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\n");
    let checkout = setup.created("triage", &[]);
    write(
        &checkout.join("mxv.toml"),
        "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n",
    );
    wait(Duration::from_secs(2));
    let pause = setup.root().join("pause");
    fs::create_dir_all(&pause).unwrap();

    let (cleaned, started) = std::thread::scope(|scope| {
        let cleaning = scope.spawn(|| {
            let output = setup
                .command(&["clean", "--all", "--yes", "--json", "--full"])
                .env("MXV_TEST_ARCHIVE_PAUSE", &pause)
                .output()
                .unwrap();
            let document: Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
            (output.status.code().unwrap(), document)
        });
        // mxv rechecked the idle workspace and waits before it archives
        // it, so the unit starts between the recheck and the archive.
        wait_for_file(&pause.join("paused"), || cleaning.is_finished());
        let started = setup.json(&["up", "-w", "triage"]);
        write(&pause.join("release"), "");
        (cleaning.join().unwrap(), started)
    });
    let (_, status) = setup.json(&["status", "-w", "triage"]);
    let runs = setup.root().join("state/mxv/runs/triage");
    let logs_survived = runs.is_dir();
    let _ = setup.json(&["down", "-w", "triage"]);

    let (exit, document) = started;
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = cleaned;
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "triage")["state"], "kept", "{document}");
    let why = reason(&document, "triage");
    assert!(why.contains("idle for"), "{why}");
    assert!(why.contains("archive refuses"), "{why}");
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert!(logs_survived, "the unit's run files survive");
    assert!(checkout.is_dir());
    assert_eq!(setup.live(), ["triage"]);
}

#[test]
fn the_dry_run_and_the_question_leave_out_a_workspace_whose_archive_refuses() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\narchive_max_file = \"4B\"\n");
    let checkout = setup.created("spike", &[]);
    write(&checkout.join(".env"), "TOKEN=abc");
    // Only this repository's mxv.toml declares data/ disposable, so the
    // unattended archive keeps it, and it holds a file over the limit.
    let fixtures = setup.created("fixtures", &[]);
    write(&fixtures.join("mxv.toml"), "disposable = [\"data/\"]\n");
    write(&fixtures.join(".gitignore"), "data/\n");
    git(&fixtures, &["add", "mxv.toml", ".gitignore"]);
    git(&fixtures, &["commit", "--quiet", "-m", "Manifest"]);
    write(&fixtures.join("data/pg.db"), "many rows");
    setup.created("triage", &[]);
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "--all", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "spike")["state"], "kept", "{document}");
    let why = reason(&document, "spike");
    assert!(why.contains("idle for"), "{why}");
    assert!(why.contains("archive refuses"), "{why}");
    assert!(why.contains("over archive_max_file"), "{why}");
    assert_eq!(row(&document, "fixtures")["state"], "kept", "{document}");
    let why = reason(&document, "fixtures");
    assert!(why.contains("archive refuses"), "{why}");
    assert!(why.contains("data/pg.db"), "{why}");
    assert_eq!(row(&document, "triage")["state"], "would_archive");
    let question = setup.question(&["clean", "--all"]);
    assert!(question.contains("Archive triage"), "{question}");
    assert!(!question.contains("spike"), "{question}");
    assert!(!question.contains("fixtures"), "{question}");
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, ["fixtures", "spike", "triage"]);
}

#[test]
fn a_workspace_whose_archive_refuses_and_that_the_disposable_pass_cleans_names_the_refusal() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\narchive_max_file = \"4B\"\n");
    let checkout = setup.created("spike", &[]);
    write(&checkout.join(".env"), "TOKEN=abc");
    write_bytes(&checkout.join("target/debug/app"), 1024);
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "--all", "--idle", "0s", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "spike")["state"],
        "would_clean",
        "{document}"
    );
    let why = reason(&document, "spike");
    assert!(why.contains("archive refuses"), "{why}");
    assert!(
        why.contains("`mxv archive --workspace spike --dry-run`"),
        "{why}"
    );

    let (exit, document) = setup.json(&["clean", "--all", "--idle", "0s", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "spike")["state"], "cleaned", "{document}");
    let why = reason(&document, "spike");
    assert!(why.contains("archive refuses"), "{why}");
    assert!(
        why.contains("`mxv archive --workspace spike --dry-run`"),
        "{why}"
    );
    assert!(!checkout.join("target").exists());
    assert_eq!(setup.live(), ["spike"]);
}

/// Commits a manifest in `checkout` that declares `declared` disposable, with
/// `test-results/` and `data/` ignored, and writes a file in each.
fn with_test_output(checkout: &Path, declared: &str) {
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [{declared}]\n"),
    );
    write(&checkout.join(".gitignore"), "test-results/\ndata/\n");
    git(checkout, &["add", "mxv.toml", ".gitignore"]);
    git(checkout, &["commit", "--quiet", "-m", "Manifest"]);
    write(&checkout.join("test-results/trace.zip"), "token");
    write(&checkout.join("data/pg.db"), "rows");
}

/// Restores the workspace `name`, and returns whether its test output and
/// its data came back.
fn restored(setup: &Setup, name: &str) -> (bool, bool) {
    let (exit, document) = setup.json(&["restore", name, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let checkout = setup.checkout(name);
    (
        checkout.join("test-results").exists(),
        checkout.join("data/pg.db").exists(),
    )
}

#[test]
fn clean_all_archives_a_workspace_with_test_output_and_deletes_it() {
    for declared in ["", "\"test-results/\", \"data/\""] {
        let setup = Setup::new();
        setup.config("archive_idle = \"1s\"\n");
        with_test_output(&setup.created("triage", &[]), declared);
        wait(Duration::from_secs(2));
        let question = setup
            .question(&["clean", "--all"])
            .replace(['\r', '\n'], "");
        assert!(
            question.contains("; volumes are kept)? `mxv restore NAME` brings each one back."),
            "{question}"
        );
        assert!(question.contains("Archive triage (idle for "), "{question}");
        assert!(!question.contains("test-results"), "{question}");

        let (exit, document) = setup.json(&["clean", "--all", "--yes"]);

        assert_eq!(exit, 0, "{document}");
        assert_eq!(row(&document, "triage")["state"], "archived", "{document}");
        assert_eq!(restored(&setup, "triage"), (false, true), "{declared}");
    }
}

#[test]
fn clean_all_archives_a_merged_workspace_with_test_output_and_deletes_it() {
    let setup = Setup::new();
    let checkout = setup.created("fix-login", &[]);
    with_test_output(&checkout, "\"test-results/\", \"data/\"");
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "fix-login")["state"],
        "archived",
        "{document}"
    );
    assert_eq!(restored(&setup, "fix-login"), (false, true));
}

#[test]
fn reclaim_archives_an_idle_workspace_and_keeps_its_test_output() {
    for declared in ["", "\"test-results/\", \"data/\""] {
        let setup = Setup::new();
        setup.config("clean_idle = \"0s\"\narchive_idle = \"1s\"\n");
        with_test_output(&setup.created("triage", &[]), declared);
        wait(Duration::from_secs(2));

        let (exit, document) = setup.json(&["reclaim", "--need", "disk=1GiB"]);

        assert_eq!(exit, 0, "{document}");
        assert_eq!(setup.archived(), ["triage"], "{document}");
        assert_eq!(restored(&setup, "triage"), (true, true), "{declared}");
    }
}

/// Makes the workspace `triage` with the checkouts `app` and `second`, whose
/// archive stopped after it deleted `app`, and returns `second`, which holds
/// test output.
fn stopped_between_checkouts(setup: &Setup) -> PathBuf {
    setup.created("triage", &["--repo", "app", "--as", "second"]);
    let second = setup.workspace("triage").join("second");
    with_test_output(&second, "");
    let (workspace, saved) = (setup.workspace("triage"), setup.root().join("saved"));
    let record = setup.root().join("state/mxv/workspaces/triage.json");
    let mut live: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-Rp")
        .args([&workspace, &saved])
        .status()
        .unwrap();
    assert!(copied.success());
    let (exit, document) = setup.json(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let mut archive: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    archive["state"] = Value::from("retiring");
    live["state"] = serde_json::json!({ "retiring": { "archive": archive["id"] } });
    write(&path, &archive.to_string());
    write(&record, &live.to_string());
    fs::remove_dir_all(saved.join("app")).unwrap();
    fs::rename(&saved, &workspace).unwrap();
    second
}

#[test]
fn reclaim_that_finishes_a_stopped_archive_keeps_the_test_output_that_still_stands() {
    for (args, kept) in [
        (&["reclaim", "--need", "disk=1GiB"][..], true),
        (&["clean", "--all", "--yes"], false),
    ] {
        let setup = Setup::new();
        let second = stopped_between_checkouts(&setup);
        let (exit, document) = setup.json(args);
        assert_eq!(exit, 0, "{document}");
        assert!(!second.exists(), "{args:?}: {document}");
        let (exit, document) = setup.json(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(
            second.join("test-results/trace.zip").exists(),
            kept,
            "{args:?}"
        );
    }
}

#[test]
fn clean_and_reclaim_archive_a_reused_name_and_keep_the_earlier_archive_under_a_dated_name() {
    for args in [
        &["clean", "--all", "--yes"][..],
        &["reclaim", "--need", "disk=1GiB"][..],
    ] {
        let setup = Setup::new();
        setup.config("clean_idle = \"0s\"\narchive_idle = \"1s\"\n");
        setup.created("triage", &[]);
        let (exit, document) = setup.json(&["archive", "-w", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        setup.created("triage", &[]);
        wait(Duration::from_secs(2));

        let (exit, printed) = setup.text(args);

        assert_eq!(exit, 0, "{printed}");
        assert!(
            printed.contains("the earlier archive of triage is now triage-"),
            "{args:?}: {printed}"
        );
        let archived = setup.archived();
        assert_eq!(archived.len(), 2, "{args:?}: {archived:?}");
        assert!(archived.contains(&"triage".to_owned()), "{archived:?}");
        assert!(setup.live().is_empty(), "{args:?}");
    }
}

#[test]
fn the_question_of_clean_all_ends_with_the_number_of_workspaces_of_each_pass() {
    let setup = Setup::new();
    setup.stopped_archive("old-api");
    for name in ["one", "two"] {
        with_test_output(&setup.created(name, &[]), "\"data/\"");
    }
    setup.merged("fix-login", &[]);

    let question = setup.question(&["clean", "--all", "--idle", "0s"]);

    let last = question.lines().last().unwrap();
    assert!(
        last.starts_with("A yes finishes the archive of the workspace old-api, deletes the disposable directories of 2 workspaces, including 2 paths that only a mxv.toml declares disposable, and archives the workspace fix-login. Go on? [y/N]"),
        "{question}"
    );

    setup.merged("fix-logout", &[]);
    let question = setup.question(&["clean", "fix-login", "fix-logout", "--idle", "0s"]);
    let last = question.lines().last().unwrap();
    assert!(
        last.starts_with("A yes archives 2 workspaces. Archive them? [y/N]"),
        "{question}"
    );
}
