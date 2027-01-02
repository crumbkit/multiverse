//! End-to-end tests of `mxv clean all`, `mxv clean disposable`, `mxv clean merged`, and the disk
//! need of `mxv reclaim`.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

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
        writeln!(stdin, "n").unwrap();
        let mut rest = Vec::new();
        stdout.read_to_end(&mut rest).unwrap();
        drop(stdin);
        child.wait().unwrap();
        String::from_utf8_lossy(&shown).into_owned()
    }

    /// Runs `mxv` with `args`, `--json` and `--full`, and returns the exit
    /// code and the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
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
    /// `main` holds, so `mxv clean merged` counts it as merged.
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

    /// Returns the names of the live workspaces.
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

    /// Returns the names of the archives.
    fn archived(&self) -> Vec<String> {
        let (exit, document) = self.json(&["list", "--archived"]);
        assert_eq!(exit, 0, "{document}");
        document["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Returns the arguments of each git call so far.
    fn git_calls(&self) -> String {
        fs::read_to_string(self.root().join("git.log")).unwrap_or_default()
    }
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
fn clean_disposable_deletes_only_disposable_directories_and_does_not_archive_or_sweep_orphans() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\n");
    let run_files = setup.root().join("state/mxv/runs/ghost");
    write(&run_files.join("notes"), "left behind\n");
    let reading = setup.created("reading-list", &[]);
    write_bytes(&reading.join("target/debug/app"), 64 * 1024);
    setup.merged("fix-login", &[]);
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "disposable", "--idle", "0s", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "reading-list")["state"], "cleaned");
    assert_eq!(row(&document, "fix-login")["state"], "kept");
    assert!(!reading.join("target").exists());
    // `mxv clean disposable` does not delete orphan run files or archive workspaces.
    assert!(run_files.exists());
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, ["fix-login", "reading-list"]);
    assert!(setup.archived().is_empty());
}

#[test]
fn clean_all_sweeps_derived_orphans_cleans_disposable_and_archives_merged() {
    let setup = Setup::new();
    let run_files = setup.root().join("state/mxv/runs/ghost");
    write(&run_files.join("notes"), "left behind\n");
    let reading = setup.created("reading-list", &[]);
    write_bytes(&reading.join("target/debug/app"), 64 * 1024);
    setup.merged("fix-login", &[]);

    let (exit, document) = setup.json(&["clean", "all", "--idle", "0s", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "reading-list")["state"],
        "cleaned",
        "{document}"
    );
    assert_eq!(
        row(&document, "fix-login")["state"],
        "archived",
        "{document}"
    );
    assert!(!reading.join("target").exists());
    assert!(!run_files.exists());
    assert_eq!(setup.live(), ["reading-list"]);
    assert_eq!(setup.archived(), ["fix-login"]);
}

#[test]
fn clean_merged_archives_merged_workspaces_and_updates_board_mounts() {
    let setup = Setup::new();
    let mount = format!("{}:/repos/app", setup.root().join("board").display());
    fs::create_dir_all(setup.root().join("board")).unwrap();
    setup.merged("fix-login", &["--board-mount", &mount]);
    setup.created("open", &[]);

    let (exit, document) = setup.json(&["clean", "merged", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "fix-login")["state"],
        "archived",
        "{document}"
    );
    assert_eq!(row(&document, "open")["state"], "kept", "{document}");
    assert!(!setup.workspace("fix-login").exists());
    assert_eq!(setup.live(), ["open"]);
    assert_eq!(setup.archived(), ["fix-login"]);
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

    let (exit, document) = setup.json(&["clean", "merged", "--yes"]);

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
    assert!(
        calls.iter().all(|call| !call.contains(MERGED_CHECK_FETCH)),
        "{calls:?}"
    );
}

#[test]
fn reclaim_need_disk_keeps_a_pinned_workspace_and_respects_archive_idle_zero() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\n");
    setup.created("triage", &[]);
    setup.created("pinned-one", &[]);
    let (exit, document) = setup.json(&["pin", "-w", "pinned-one"]);
    assert_eq!(exit, 0, "{document}");
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1GiB"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "triage")["state"], "archived", "{document}");
    assert_eq!(row(&document, "pinned-one")["state"], "kept", "{document}");
    assert!(
        reason(&document, "pinned-one").contains("pinned"),
        "{document}"
    );
    assert_eq!(setup.live(), ["pinned-one"]);
    assert_eq!(setup.archived(), ["triage"]);

    setup.config("archive_idle = \"0\"\nclean_idle = \"0s\"\n");
    setup.created("unpinned", &[]);
    wait(Duration::from_secs(1));
    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1GiB"]);
    assert_eq!(exit, 0, "{document}");
    assert_ne!(
        row(&document, "unpinned")["state"],
        "archived",
        "{document}"
    );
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
                .command(&["reclaim", "--need", "disk=1GiB", "--json", "--full"])
                .env("MXV_TEST_ARCHIVE_PAUSE", &pause)
                .output()
                .unwrap();
            let document: Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
            (output.status.code().unwrap(), document)
        });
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

/// Commits a manifest in `checkout` that declares `declared` disposable, with
/// `data/` ignored, and writes a file in it.
fn with_declared(checkout: &Path, declared: &str) {
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [{declared}]\n"),
    );
    write(&checkout.join(".gitignore"), "data/\n");
    git(checkout, &["add", "mxv.toml", ".gitignore"]);
    git(checkout, &["commit", "--quiet", "-m", "Manifest"]);
    write(&checkout.join("data/pg.db"), "rows");
}

#[test]
fn the_question_of_clean_all_names_the_workspaces_and_declared_paths() {
    let setup = Setup::new();
    for name in ["one", "two"] {
        with_declared(&setup.created(name, &[]), "\"data/\"");
    }

    let question = setup.question(&["clean", "disposable", "--idle", "0s"]);

    let last = question.lines().last().unwrap();
    assert!(
        last.starts_with("A yes deletes the disposable directories of 2 workspaces, including 2 paths that only a mxv.toml declares disposable. Delete them? [y/N]"),
        "{question}"
    );
}

#[test]
fn clean_all_asks_before_sweeping_derived_orphans_alone() {
    let setup = Setup::new();
    let run_files = setup.root().join("state/mxv/runs/ghost");
    write(&run_files.join("notes"), "left behind\n");

    let (exit, document) = setup.json(&["clean", "all", "--idle", "0s"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert!(run_files.exists());

    let question = setup.question(&["clean", "all", "--idle", "0s"]);
    assert!(question.contains("orphaned run files"), "{question}");
    assert!(run_files.exists());

    let (exit, document) = setup.json(&["clean", "all", "--idle", "0s", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!run_files.exists());
}

#[test]
fn clean_all_yes_without_disposable_keeps_merged_workspace_with_manifest_disposable_paths() {
    let setup = Setup::new();
    let checkout = setup.created("fix-login", &[]);
    with_declared(&checkout, "\"data/\"");
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
    write_bytes(&checkout.join("target/debug/app"), 64 * 1024);

    let (exit, document) = setup.json(&["clean", "all", "--idle", "0s", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "fix-login")["state"],
        "cleaned",
        "{document}"
    );
    assert!(!checkout.join("target").exists());
    assert!(checkout.join("data/pg.db").exists());
    assert_eq!(setup.live(), ["fix-login"]);
    assert!(setup.archived().is_empty());

    let (exit, document) = setup.json(&["clean", "all", "--idle", "0s", "--yes", "--disposable"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "fix-login")["state"],
        "archived",
        "{document}"
    );
    assert_eq!(setup.archived(), ["fix-login"]);
}

#[test]
fn clean_all_keeps_pinned_merged_workspace() {
    let setup = Setup::new();
    setup.merged("fix-login", &[]);
    let (exit, document) = setup.json(&["pin", "-w", "fix-login"]);
    assert_eq!(exit, 0, "{document}");

    let (exit, document) = setup.json(&["clean", "all", "--idle", "0s", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "fix-login")["state"], "kept", "{document}");
    assert_eq!(setup.live(), ["fix-login"]);
    assert!(setup.archived().is_empty());
}
