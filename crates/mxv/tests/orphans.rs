//! End-to-end tests of what `mxv repair --orphans` names before it deletes.
//! Each test runs the built `mxv` binary in a temporary directory with a
//! stub docker, and answers the question at a pseudo-terminal, so no test
//! needs a docker daemon.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Stdio};

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};

/// The id of a removed workspace that left only docker volumes.
const VOLUMES_ONLY: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f801";

/// The id of a removed workspace that left its logs and docker volumes.
const WITH_LOGS: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// The command that lists and deletes docker volumes too.
const SWEEP: &[&str] = &["repair", "--orphans", "--delete-volumes"];

/// The sentence of the question about what phase's sweep removes.
const PHASE: &str = "phase's sweep first stops the processes and removes the containers, networks and run volumes that each run record names.";

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the state that a removed workspace left"
    )]
    fs::write(path, text).unwrap();
}

/// Returns the docker name of the volume `kind` of the workspace id `id`,
/// `phase-<hash>.<kind>`, whose hash is the 64-bit FNV-1a hash of the id.
fn volume(id: &str, kind: &str) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let hash = id.bytes().fold(OFFSET, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    format!("phase-{hash:016x}.{kind}")
}

/// Returns `text` with each size, such as `(4.0 KiB)`, as `(SIZE)`, because
/// the space that a file takes differs between file systems.
fn without_sizes(text: &str) -> String {
    let mut parts = text.split('(');
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        shown.push('(');
        match part.split_once(')') {
            Some((size, rest)) if size.ends_with('B') && size.starts_with(char::is_numeric) => {
                shown.push_str("SIZE)");
                shown.push_str(rest);
            }
            _ => shown.push_str(part),
        }
    }
    shown
}

/// A temporary directory with mxv's state and a stub docker, whose volumes
/// are the files of `docker/volumes`, so a test can add or delete one while
/// a question waits.
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let docker = setup.docker();
        fs::create_dir_all(docker.join("volumes")).unwrap();
        let script = format!(
            r#"#!/bin/sh
cd '{docker}' || exit 1
echo "$*" >> calls
for last; do :; done
case "$1 $2" in
'version --format') echo 29.0.0 ;;
'container ls') ;;
'volume ls')
  echo x >> lists
  if [ -e fail-from ] && [ "$(wc -l < lists)" -ge "$(cat fail-from)" ]; then
    echo 'the stub docker cannot list' >&2
    exit 1
  fi
  only= quiet=
  for word; do
    case "$word" in
    label=mxv.workspace-id=*) only=${{word#label=mxv.workspace-id=}} ;;
    --quiet) quiet=1 ;;
    esac
  done
  for name in $(ls volumes); do
    id=$(cat "volumes/$name")
    if [ -n "$only" ] && [ "$only" != "$id" ]; then continue; fi
    if [ -n "$quiet" ]; then
      echo "$name"
    else
      printf '%s\t%s\t%s\n' "$name" "$id" "{runs}/$id.json"
    fi
  done ;;
'volume inspect')
  if [ ! -e "volumes/$last" ]; then
    echo "Error response from daemon: get $last: no such volume" >&2
    exit 1
  fi
  id=$(cat "volumes/$last")
  printf '{{"mxv.volume":"%s","mxv.workspace-id":"%s","mxv.run-record":"%s"}}\n' \
    "${{last##*.}}" "$id" "{runs}/$id.json" ;;
'volume rm')
  if [ -e "refuse-$last" ]; then
    echo "Error response from daemon: remove $last: volume is in use" >&2
    exit 1
  fi
  rm "volumes/$last"
  echo "$last" ;;
*)
  echo "the stub docker has no answer to $*" >&2
  exit 1 ;;
esac
"#,
            docker = docker.display(),
            runs = setup.state().join("phase/runs").display(),
        );
        let program = docker.join("bin/docker");
        write(&program, &script);
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        setup
    }

    /// Returns a setup with what two removed workspaces left: the volumes
    /// `cache` and `db` of one, and the logs and the volumes `books` and
    /// `photos` of the other.
    fn two_removed_workspaces() -> Self {
        let setup = Self::new();
        for (id, kind) in [
            (VOLUMES_ONLY, "cache"),
            (VOLUMES_ONLY, "db"),
            (WITH_LOGS, "books"),
            (WITH_LOGS, "photos"),
        ] {
            setup.add_volume(id, kind);
        }
        write(&setup.logs(WITH_LOGS).join("web.log"), "ready\n");
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn state(&self) -> PathBuf {
        self.root().join("state/mxv")
    }

    fn docker(&self) -> PathBuf {
        self.root().join("docker")
    }

    fn logs(&self, id: &str) -> PathBuf {
        self.state().join("phase/logs").join(id)
    }

    fn run_record(&self, id: &str) -> PathBuf {
        self.state().join("phase/runs").join(format!("{id}.json"))
    }

    /// Writes a run record of `id` that names nothing to stop, which
    /// phase's sweep deletes.
    fn plant_run_record(&self, id: &str) {
        let record = json!({
            "schema": "phase/run/v7",
            "workspace": id,
            "plan_hash": "0".repeat(64),
            "keepers": [],
            "processes": [],
            "containers": [],
            "networks": [],
            "volumes": [],
        });
        write(&self.run_record(id), &record.to_string());
    }

    /// Gives the stub docker the volume `kind` of the workspace id `id`.
    fn add_volume(&self, id: &str, kind: &str) {
        write(&self.docker().join("volumes").join(volume(id, kind)), id);
    }

    /// Returns the names of the stub docker's volumes, in name order.
    fn volumes(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.docker().join("volumes"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Returns the names of the volumes that mxv asked docker to delete, in
    /// the order that it asked.
    fn asked_to_delete(&self) -> Vec<String> {
        fs::read_to_string(self.docker().join("calls"))
            .unwrap_or_default()
            .lines()
            .filter_map(|call| call.strip_prefix("volume rm -- "))
            .map(str::to_owned)
            .collect()
    }

    /// Returns the variables of each run: the workspace root, the XDG
    /// directories, the stub docker first on the search path, and git
    /// without the person's configuration.
    fn variables(&self) -> Vec<(String, String)> {
        let root = self.root();
        let at = |name: &str| root.join(name).display().to_string();
        let mut variables = vec![
            ("HOME".to_owned(), at("home")),
            ("PATH".to_owned(), format!("{}:{PATH}", at("docker/bin"))),
            ("MXV_ROOT".to_owned(), at("mxv")),
            ("XDG_CONFIG_HOME".to_owned(), at("config")),
            ("XDG_STATE_HOME".to_owned(), at("state")),
            ("XDG_DATA_HOME".to_owned(), at("data")),
            ("XDG_CACHE_HOME".to_owned(), at("cache")),
        ];
        variables.extend(
            GIT_ENV
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        variables
    }

    /// Runs `mxv` with `args` and no terminal, and returns the exit code
    /// and what it printed to standard output.
    fn text(&self, args: &[&str]) -> (i32, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .current_dir(self.root())
            .env_clear();
        for (name, value) in self.variables() {
            command = command.env(name, value);
        }
        let output = command.args(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }

    /// Runs `mxv` with `args` and `--json` and no terminal, and returns the
    /// exit code and the document that it printed.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let (exit, text) = self.text(&[args, &["--json"]].concat());
        let document =
            serde_json::from_str(&text).unwrap_or_else(|error| panic!("{args:?}: {error}: {text}"));
        (exit, document)
    }

    /// Archives a workspace `docs` that has an ignored `.env`, deletes its
    /// pins and moves the archive aside with `mxv repair`. It returns the
    /// directory of the archive and the one of its ignored files.
    fn move_archive_aside(&self) -> (PathBuf, PathBuf) {
        repository(&self.root());
        let (exit, document) = self.json(&["new", "docs", "--repo", "app", "--no-sweep"]);
        assert_eq!(exit, 0, "{document}");
        let checkout = self.root().join("mxv/docs/app");
        write(&checkout.join(".gitignore"), ".env\n");
        git(&checkout, &["add", ".gitignore"]);
        git(&checkout, &["commit", "--quiet", "-m", "Ignore"]);
        write(&checkout.join(".env"), "SECRET=1\n");
        let (exit, document) = self.json(&["archive", "-w", "docs", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let path = self.state().join("archives/docs/archive.json");
        let text = fs::read_to_string(&path).unwrap();
        write(
            &path,
            &text.replace("\"state\": \"archived\"", "\"state\": \"retired\""),
        );
        let record: Value = serde_json::from_str(&text).unwrap();
        let checkout = &record["checkouts"][0];
        git(
            Path::new(checkout["mirror"].as_str().unwrap()),
            &["update-ref", "-d", checkout["pin"].as_str().unwrap()],
        );
        let (exit, document) = self.json(&["repair", "docs", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let aside = PathBuf::from(document["data"]["kept"][0].as_str().unwrap());
        let data = self
            .root()
            .join("data/mxv/archives")
            .join(record["id"].as_str().unwrap());
        assert!(aside.is_dir() && data.is_dir(), "{document}");
        (aside, data)
    }

    /// Returns the lines that name what the two removed workspaces left,
    /// each item's line starting with `verb`, such as `mxv would delete`.
    fn two_items(&self, verb: &str) -> String {
        format!("{}\n{}", self.first_item(verb), self.second_item(verb, ""))
    }

    /// Returns the lines of the workspace that left only volumes.
    fn first_item(&self, verb: &str) -> String {
        format!(
            "{verb} the docker volumes of the workspace id {VOLUMES_ONLY}, which no record holds, and the data in them:\n  docker volume \"{}\"\n  docker volume \"{}\"",
            volume(VOLUMES_ONLY, "cache"),
            volume(VOLUMES_ONLY, "db"),
        )
    }

    /// Returns the lines of the workspace that left its logs and volumes,
    /// with `why` before the colon.
    fn second_item(&self, verb: &str, why: &str) -> String {
        format!(
            "{verb} phase's run record and logs of the workspace id {WITH_LOGS} (SIZE), which no record holds, with its docker volumes and the data in them{why}:\n  \"{}\"\n  docker volume \"{}\"\n  docker volume \"{}\"",
            self.logs(WITH_LOGS).display(),
            volume(WITH_LOGS, "books"),
            volume(WITH_LOGS, "photos"),
        )
    }
}

/// A run of `mxv` that waits at its question in a terminal, which the
/// `script` program provides, because mxv asks only a terminal.
struct Asked {
    #[expect(
        clippy::disallowed_types,
        reason = "the test talks to the terminal program while it runs, which the snapshot harness cannot do"
    )]
    child: std::process::Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    /// What the terminal showed up to the end of the question, without the
    /// sizes.
    question: String,
}

impl Asked {
    /// Starts `mxv` with `args`, and returns once the question is on the
    /// terminal.
    fn start(setup: &Setup, args: &[&str]) -> Self {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv")];
        words.extend(args);
        let line = words.join(" ");
        let args: Vec<&str> = if cfg!(target_os = "macos") {
            ["-q", "-e", "/dev/null"].into_iter().chain(words).collect()
        } else {
            vec!["-q", "-e", "-c", line.as_str(), "/dev/null"]
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts mxv in a terminal, which the snapshot harness cannot make"
        )]
        let mut child = std::process::Command::new("script")
            .args(args)
            .env_clear()
            .envs(setup.variables())
            .current_dir(setup.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut chunk = [0; 4096];
        while !String::from_utf8_lossy(&shown).contains("[y/N] ") {
            let count = stdout.read(&mut chunk).unwrap();
            assert_ne!(
                count,
                0,
                "mxv ended before it asked: {}",
                String::from_utf8_lossy(&shown)
            );
            shown.extend_from_slice(&chunk[..count]);
        }
        Self {
            child,
            stdin,
            stdout,
            question: without_sizes(&String::from_utf8_lossy(&shown).replace("\r\n", "\n")),
        }
    }

    /// Answers the question, waits for the end of the run, and returns the
    /// exit code and what the terminal showed after the question, without
    /// the sizes.
    fn answer(mut self, answer: &str) -> (i32, String) {
        writeln!(self.stdin, "{answer}").unwrap();
        let mut shown = Vec::new();
        self.stdout.read_to_end(&mut shown).unwrap();
        drop(self.stdin);
        let exit = self.child.wait().unwrap().code().unwrap();
        let shown = String::from_utf8_lossy(&shown).replace("\r\n", "\n");
        (exit, without_sizes(&shown))
    }
}

#[test]
fn the_question_and_the_dry_run_name_every_volume_of_two_removed_workspaces() {
    let setup = Setup::two_removed_workspaces();
    let items = setup.two_items("mxv would delete");

    let (exit, shown) = setup.text(&[SWEEP, &["--dry-run"]].concat());
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(without_sizes(&shown), format!("{items}\n"));

    let asked = Asked::start(&setup, SWEEP);
    assert_eq!(
        asked.question,
        format!("{items}\n{PHASE}\nDelete 1 path and 4 docker volumes? [y/N] ")
    );
    asked.answer("n");
}

#[test]
fn the_json_dry_run_lists_every_path_and_volume_of_two_removed_workspaces() {
    let setup = Setup::two_removed_workspaces();
    setup.plant_run_record(WITH_LOGS);

    let (exit, document) = setup.json(&[SWEEP, &["--dry-run"]].concat());
    assert_eq!(exit, 0, "{document}");
    let rows = document["data"]["orphans"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{document}");
    let cache = volume(VOLUMES_ONLY, "cache");
    assert_eq!(rows[0]["id"], VOLUMES_ONLY, "{document}");
    assert_eq!(rows[0]["path"], cache, "{document}");
    assert_eq!(rows[0]["paths"], json!([]), "{document}");
    assert_eq!(
        rows[0]["volumes"],
        json!([cache, volume(VOLUMES_ONLY, "db")]),
        "{document}"
    );
    let record = setup.run_record(WITH_LOGS).display().to_string();
    assert_eq!(rows[1]["id"], WITH_LOGS, "{document}");
    assert_eq!(rows[1]["path"], record, "{document}");
    assert_eq!(
        rows[1]["paths"],
        json!([record, setup.logs(WITH_LOGS).display().to_string()]),
        "{document}"
    );
    assert_eq!(
        rows[1]["volumes"],
        json!([volume(WITH_LOGS, "books"), volume(WITH_LOGS, "photos")]),
        "{document}"
    );
    assert_eq!(setup.volumes().len(), 4);
}

#[test]
fn a_no_keeps_every_named_path_and_volume() {
    let setup = Setup::two_removed_workspaces();
    setup.plant_run_record(WITH_LOGS);
    let volumes = setup.volumes();

    let (exit, shown) = Asked::start(&setup, SWEEP).answer("n");

    assert_eq!(exit, 1, "{shown}");
    assert!(
        shown.contains("the answer was not yes, so the command changed nothing")
            && shown.contains("mxv::confirmation::declined"),
        "{shown}"
    );
    assert_eq!(setup.volumes(), volumes);
    assert_eq!(setup.asked_to_delete(), Vec::<String>::new());
    assert!(setup.run_record(WITH_LOGS).exists());
    assert!(setup.logs(WITH_LOGS).join("web.log").exists());
}

#[test]
fn a_yes_deletes_exactly_the_named_paths_and_volumes() {
    let setup = Setup::two_removed_workspaces();

    let asked = Asked::start(&setup, SWEEP);
    let question = asked.question.clone();
    let (exit, shown) = asked.answer("y");

    assert_eq!(exit, 0, "{shown}");
    let deleted = setup.asked_to_delete();
    assert_eq!(deleted.len(), 4, "{shown}");
    for name in &deleted {
        assert!(
            question.contains(&format!("\n  docker volume \"{name}\"\n")),
            "a yes deleted {name}, which the question did not name: {question}"
        );
    }
    assert!(shown.contains(&setup.two_items("mxv deleted")), "{shown}");
    assert_eq!(setup.volumes(), Vec::<String>::new());
    assert!(!setup.logs(WITH_LOGS).exists());
}

#[test]
fn a_volume_that_appears_after_the_question_keeps_its_whole_item() {
    let setup = Setup::two_removed_workspaces();
    setup.plant_run_record(WITH_LOGS);

    let asked = Asked::start(&setup, SWEEP);
    setup.add_volume(WITH_LOGS, "late");
    let (exit, shown) = asked.answer("y");

    assert_eq!(exit, 0, "{shown}");
    assert!(shown.contains(&setup.first_item("mxv deleted")), "{shown}");
    assert!(
        shown.contains(&format!(
            "mxv kept phase's run record and logs of the workspace id {WITH_LOGS} (SIZE), which no record holds, with its docker volumes and the data in them, because another command changed it after mxv listed it:\n  \"{}\"\n  \"{}\"\n  docker volume \"{}\"\n  docker volume \"{}\"",
            setup.run_record(WITH_LOGS).display(),
            setup.logs(WITH_LOGS).display(),
            volume(WITH_LOGS, "books"),
            volume(WITH_LOGS, "photos"),
        )),
        "{shown}"
    );
    let mut kept = ["books", "late", "photos"].map(|kind| volume(WITH_LOGS, kind));
    kept.sort();
    assert_eq!(setup.volumes(), kept);
    // phase's sweep, which deletes the run record, did not run.
    assert!(setup.run_record(WITH_LOGS).exists());
    assert!(setup.logs(WITH_LOGS).join("web.log").exists());

    // The next repair names the new volume too.
    let (exit, document) = setup.json(&[SWEEP, &["--dry-run"]].concat());
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["orphans"][0]["volumes"],
        json!(kept),
        "{document}"
    );
}

#[test]
fn the_first_volume_of_an_id_that_had_none_keeps_its_whole_item() {
    let setup = Setup::new();
    write(&setup.logs(WITH_LOGS).join("web.log"), "ready\n");

    let asked = Asked::start(&setup, SWEEP);
    setup.add_volume(WITH_LOGS, "late");
    let (exit, shown) = asked.answer("y");

    assert_eq!(exit, 0, "{shown}");
    assert!(
        shown.contains("because another command changed it after mxv listed it."),
        "{shown}"
    );
    assert_eq!(setup.volumes(), [volume(WITH_LOGS, "late")]);
    assert!(setup.logs(WITH_LOGS).join("web.log").exists());
}

#[test]
fn a_volume_that_is_gone_after_the_question_does_not_keep_the_rest() {
    let setup = Setup::two_removed_workspaces();

    let asked = Asked::start(&setup, SWEEP);
    let photos = volume(WITH_LOGS, "photos");
    fs::remove_file(setup.docker().join("volumes").join(&photos)).unwrap();
    let (exit, shown) = asked.answer("y");

    assert_eq!(exit, 0, "{shown}");
    assert_eq!(setup.volumes(), Vec::<String>::new());
    assert!(!setup.logs(WITH_LOGS).exists());
    assert!(!setup.asked_to_delete().contains(&photos));
    // The report names only the volumes that mxv deleted.
    assert!(!shown.contains(&photos), "{shown}");
    assert!(shown.contains(&volume(WITH_LOGS, "books")), "{shown}");
}

#[test]
fn a_workspace_that_becomes_an_orphan_after_the_question_is_kept() {
    let setup = Setup::two_removed_workspaces();
    repository(&setup.root());
    let (exit, document) = setup.json(&["new", "triage", "--repo", "app", "--no-sweep"]);
    assert_eq!(exit, 0, "{document}");
    let record = setup.state().join("workspaces/triage.json");
    let stored: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    let id = stored["id"].as_str().unwrap();
    setup.add_volume(id, "data");
    write(&setup.logs(id).join("web.log"), "ready\n");

    let asked = Asked::start(&setup, SWEEP);
    assert!(!asked.question.contains(id), "{}", asked.question);
    fs::remove_file(&record).unwrap();
    let (exit, shown) = asked.answer("y");

    assert_eq!(exit, 0, "{shown}");
    assert!(shown.contains(&setup.two_items("mxv deleted")), "{shown}");
    assert!(!shown.contains(id), "{shown}");
    assert_eq!(setup.volumes(), [volume(id, "data")]);
    assert!(setup.logs(id).join("web.log").exists());
}

#[test]
fn a_docker_that_fails_the_second_listing_leaves_the_id_whole() {
    // After the yes, mxv lists the volumes of every id and then those of
    // the one it deletes. Either listing may be the one that fails.
    for failing in ["2", "3"] {
        let setup = Setup::new();
        setup.add_volume(WITH_LOGS, "books");
        setup.plant_run_record(WITH_LOGS);
        write(&setup.logs(WITH_LOGS).join("web.log"), "ready\n");
        write(&setup.docker().join("fail-from"), failing);

        let (exit, document) = setup.json(&[SWEEP, &["--yes"]].concat());

        assert_eq!(exit, 1, "{failing}: {document}");
        let row = &document["data"]["orphans"][0];
        assert_eq!(row["state"], "kept", "{failing}: {document}");
        assert_eq!(
            document["failures"][0]["code"], "mxv::docker::failed",
            "{failing}: {document}"
        );
        assert_eq!(setup.volumes(), [volume(WITH_LOGS, "books")]);
        assert!(setup.run_record(WITH_LOGS).exists(), "{failing}");
        assert!(setup.logs(WITH_LOGS).join("web.log").exists(), "{failing}");
    }
}

#[test]
fn a_volume_that_docker_refuses_to_delete_stays_with_the_logs_and_the_next_item_goes() {
    let setup = Setup::two_removed_workspaces();
    let db = volume(VOLUMES_ONLY, "db");
    let photos = volume(WITH_LOGS, "photos");
    write(&setup.docker().join(format!("refuse-{photos}")), "");

    let (exit, shown) = Asked::start(&setup, SWEEP).answer("y");

    assert_eq!(exit, 1, "{shown}");
    assert!(shown.contains(&setup.first_item("mxv deleted")), "{shown}");
    assert!(
        shown.contains(&format!(
            "mxv began to delete phase's run record and logs of the workspace id {WITH_LOGS} (SIZE), which no record holds, with its docker volumes and the data in them, and stopped, because "
        )),
        "{shown}"
    );
    assert!(
        shown.contains(&format!(
            ". Part of it may be gone:\n  \"{}\"\n  docker volume \"{}\"\n  docker volume \"{photos}\"\n",
            setup.logs(WITH_LOGS).display(),
            volume(WITH_LOGS, "books"),
        )),
        "{shown}"
    );
    assert_eq!(setup.volumes(), std::slice::from_ref(&photos));
    assert!(setup.logs(WITH_LOGS).join("web.log").exists());

    // With --json, the volume of the first item is refused, and mxv still
    // deletes the second item.
    let setup = Setup::two_removed_workspaces();
    write(&setup.docker().join(format!("refuse-{db}")), "");
    let (exit, document) = setup.json(&[SWEEP, &["--yes"]].concat());
    assert_eq!(exit, 1, "{document}");
    let rows = document["data"]["orphans"].as_array().unwrap();
    assert_eq!(rows[0]["state"], "partly_deleted", "{document}");
    assert_eq!(rows[1]["state"], "deleted", "{document}");
    assert_eq!(setup.volumes(), [db]);
    assert!(!setup.logs(WITH_LOGS).exists());
}

#[test]
fn a_labelled_volume_that_mxv_did_not_make_is_kept_and_not_reported_as_deleted() {
    let setup = Setup::new();
    // A person's copy of a volume has the labels of the first and a name
    // that phase never gives a volume.
    write(&setup.docker().join("volumes/copy-of.db"), VOLUMES_ONLY);

    let (exit, shown) = setup.text(&[SWEEP, &["--yes"]].concat());

    assert_eq!(exit, 0, "{shown}");
    assert_eq!(
        shown,
        format!(
            "mxv kept the docker volume of the workspace id {VOLUMES_ONLY}, which no record holds, and the data in it, because docker holds no volume of it that mxv made:\n  docker volume \"copy-of.db\"\n"
        )
    );
    assert_eq!(setup.volumes(), ["copy-of.db"]);
}

#[test]
fn the_question_names_the_ignored_files_of_a_moved_aside_archive() {
    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();

    let asked = Asked::start(&setup, &["repair", "--orphans", "--delete-aside"]);
    let lines = format!(
        "an archive that mxv repair moved aside because its pins were gone (SIZE), with its ignored files:\n  \"{}\"\n  \"{}\"\n",
        aside.display(),
        data.display()
    );
    assert_eq!(
        asked.question,
        format!("mxv would delete {lines}Delete 2 paths? [y/N] ")
    );
    let (exit, shown) = asked.answer("y");
    assert_eq!(exit, 0, "{shown}");
    assert!(shown.contains(&format!("mxv deleted {lines}")), "{shown}");
    assert!(!aside.exists() && !data.exists());
}

#[test]
fn the_question_names_a_run_record_its_logs_and_the_service_data() {
    let setup = Setup::new();
    setup.plant_run_record(WITH_LOGS);
    write(&setup.logs(WITH_LOGS).join("web.log"), "ready\n");
    let services = setup.root().join("data/mxv/services").join(WITH_LOGS);
    write(&services.join("postgres/PG_VERSION"), "18\n");

    // Without --delete-volumes, mxv asks docker nothing.
    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!(
            "mxv would delete phase's run record and logs of the workspace id {WITH_LOGS} (SIZE), which no record holds:\n  \"{}\"\n  \"{}\"\nmxv would delete \"{}\" (SIZE), the service data of the workspace id {WITH_LOGS}, which no record holds.\n{PHASE}\nService data holds a workspace's PostgreSQL databases.\nDelete 3 paths? [y/N] ",
            setup.run_record(WITH_LOGS).display(),
            setup.logs(WITH_LOGS).display(),
            services.display(),
        )
    );
    let (exit, shown) = asked.answer("y");
    assert_eq!(exit, 0, "{shown}");
    assert!(!setup.run_record(WITH_LOGS).exists());
    assert!(!setup.logs(WITH_LOGS).exists() && !services.exists());
    assert!(!setup.docker().join("calls").exists(), "{shown}");
}

#[test]
fn the_question_about_one_leftover_names_its_path() {
    let setup = Setup::new();
    let files = setup.state().join("runs/triage");
    write(&files.join("notes"), "left behind\n");

    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!(
            "mxv would delete \"{}\" (SIZE), the run files of triage, which no workspace has.\nDelete 1 path? [y/N] ",
            files.display()
        )
    );
    let (exit, shown) = asked.answer("y");
    assert_eq!(exit, 0, "{shown}");
    assert!(!files.exists());
}

#[test]
fn the_question_names_the_mysql_databases_of_orphaned_service_data() {
    let setup = Setup::new();
    let services = setup.root().join("data/mxv/services").join(WITH_LOGS);
    write(&services.join("mysql/ibdata1"), "");
    let item = format!(
        "mxv would delete \"{}\" (SIZE), the service data of the workspace id {WITH_LOGS}, which no record holds.\n",
        services.display()
    );

    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!("{item}Service data holds a workspace's MySQL databases.\nDelete 1 path? [y/N] ")
    );
    let (exit, shown) = asked.answer("n");
    assert_eq!(exit, 1, "{shown}");
    assert!(shown.contains("mxv::confirmation::declined"), "{shown}");
    assert!(services.exists());

    write(&services.join("postgres/PG_VERSION"), "18\n");
    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!(
            "{item}Service data holds a workspace's PostgreSQL and MySQL databases.\nDelete 1 path? [y/N] "
        )
    );
    let (exit, shown) = asked.answer("n");
    assert_eq!(exit, 1, "{shown}");
    assert!(shown.contains("mxv::confirmation::declined"), "{shown}");
    assert!(services.exists());
}
