//! The end-to-end tests of access that needs no person's yes: what an agent's
//! `mxv up` starts without a grant, what it refuses, and the question that a
//! person reads at a terminal. No secret is read, and every reference is made up.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a repository, read what mxv wrote and run the command at a terminal"
)]

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "the tests type an answer, which `script` cannot do"
)]
mod terminal;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};
use crate::terminal::script_args;

/// A unit in the sandbox that writes `target` until it is stopped.
#[cfg(target_os = "macos")]
const ROUTINE: &str = "[processes.api]\nargv = [\"/bin/sh\", \"-c\", \"echo made > target/made; echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\npermissions = { write = [\"target\"] }\n";

/// Two units with only routine access, which connect to each other's names.
const TWO: &str = "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\"] }\n\n[processes.web]\nargv = [\"true\"]\ndepends_on = [\"api\"]\npermissions = { write = [\"web/node_modules/.vite\"], connect = [\"api\"] }\n";

/// A temporary directory with the workspace `triage` of the repository `app`,
/// which it stops when it is dropped. The per-user temporary directory is
/// protected from the sandbox, so the files lie in the build's target directory.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    /// Returns the setup whose checkout declares `manifest` and ignores `target/`
    /// and `node_modules/`.
    fn new(manifest: &str) -> Self {
        let setup = Self {
            dir: build_dir::test_dir(),
        };
        repository(&setup.root());
        let (exit, document) = setup.json(&["new", "triage", "--repo", "app", "--no-sweep"]);
        assert_eq!(exit, 0, "{document}");
        setup.write(".gitignore", "target/\nnode_modules/\n");
        setup.write("mxv.toml", manifest);
        setup
    }

    /// Returns the real path of the temporary directory.
    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Returns the workspace's checkout.
    fn checkout(&self) -> PathBuf {
        self.root().join("mxv/triage/app")
    }

    /// Writes `text` to the file `path` of the checkout.
    fn write(&self, path: &str, text: &str) {
        let path = self.checkout().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Returns `program` with only the variables of a run.
    fn command(&self, program: &str) -> Command {
        let root = self.root();
        let mut command = Command::new(program);
        command
            .current_dir(&root)
            .env_clear()
            .env("HOME", root.join("home"))
            .env("PATH", PATH)
            .env("MXV_ROOT", root.join("mxv"))
            .envs(GIT_ENV.iter().copied());
        for name in ["CONFIG", "STATE", "DATA", "CACHE"] {
            command.env(format!("XDG_{name}_HOME"), root.join(name.to_lowercase()));
        }
        command
    }

    /// Runs `mxv` with `args` and `--json` and no terminal, as an agent does, and
    /// returns the exit code and the document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        self.json_with(args, &[])
    }

    /// Runs `mxv` as [`Setup::json`] does, with `variables` added.
    fn json_with(&self, args: &[&str], variables: &[(&str, &str)]) -> (i32, Value) {
        let output = self
            .command(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .arg("--json")
            .envs(variables.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args` and returns its standard output.
    fn text(&self, args: &[&str]) -> String {
        let output = self
            .command(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs `mxv` with `args` at a terminal of 80 columns and 24 rows, types each
    /// of `answers` at a question, and returns what the terminal showed.
    fn typed(&self, args: &[&str], answers: &[&str]) -> String {
        let sized = "stty rows 24 cols 80; exec \"$@\"".to_owned();
        let mut words = vec!["sh".to_owned(), "-c".to_owned(), sized, "sh".to_owned()];
        words.push(env!("CARGO_BIN_EXE_mxv").to_owned());
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        let mut child = self
            .command("script")
            .args(script_args(&words))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (mut shown, mut chunk) = (Vec::new(), [0; 4096]);
        let mut answers = answers.iter();
        loop {
            let count = stdout.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            shown.extend_from_slice(&chunk[..count]);
            if String::from_utf8_lossy(&shown).ends_with("? [y/N] ") {
                writeln!(stdin, "{}", answers.next().unwrap()).unwrap();
            }
        }
        drop(stdin);
        child.wait().unwrap();
        let shown = String::from_utf8_lossy(&shown).replace("\r\n", "\n");
        assert!(answers.next().is_none(), "{shown}");
        shown
    }

    /// Returns the grant files that phase holds.
    fn grant_files(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.root().join("state/mxv/phase/grants")) else {
            return Vec::new();
        };
        entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect()
    }

    /// Returns the `asks` of `mxv up`, which must refuse and write nothing.
    fn refused(&self, variables: &[(&str, &str)]) -> Vec<String> {
        let (exit, document) = self.json_with(&["up", "-w", "triage"], variables);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(
            document["code"], "mxv::permissions::not_granted",
            "{document}"
        );
        assert!(self.grant_files().is_empty());
        let asks = document["fields"]["asks"].as_array().unwrap().iter();
        asks.map(|ask| ask.as_str().unwrap().to_owned()).collect()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let stopped = self
            .command(env!("CARGO_BIN_EXE_mxv"))
            .args(["down", "-w", "triage"])
            .output();
        drop(stopped);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_agents_up_with_only_routine_access_starts_and_writes_no_grant_file() {
    let setup = Setup::new(ROUTINE);

    let agent = [("AGENT", "claude-code")];
    let (exit, document) = setup.json_with(&["up", "-w", "triage"], &agent);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"][0]["state"], "running", "{document}");
    assert!(setup.checkout().join("target/made").exists());
    assert!(setup.grant_files().is_empty(), "{:?}", setup.grant_files());
    let (exit, document) = setup.json_with(&["restart", "-w", "triage"], &agent);
    assert_eq!(exit, 0, "{document}");
    let ran = ["exec", "-w", "triage", "api", "--", "/bin/ls"];
    assert!(setup.text(&ran).contains("mxv.toml"));
    assert!(setup.grant_files().is_empty(), "{:?}", setup.grant_files());
}

#[cfg(target_os = "macos")]
#[test]
fn a_build_folder_swapped_for_a_link_between_two_starts_is_refused() {
    let setup = Setup::new(ROUTINE);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    // What a process that may write `target` can do.
    let target = setup.checkout().join("target");
    fs::remove_dir_all(&target).unwrap();
    fs::create_dir(setup.checkout().join(".claude")).unwrap();
    std::os::unix::fs::symlink(".claude", &target).unwrap();

    let asks = setup.refused(&[]);

    assert_eq!(
        asks,
        ["api, nothing granted before, asks to write to \"target\" in its checkout"]
    );
    assert!(!setup.checkout().join(".claude/made").exists());
}

#[test]
fn an_agent_is_refused_only_for_what_leaves_the_workspace() {
    let setup = Setup::new(&format!(
        "{TWO}\n[processes.jobs]\nargv = [\"true\"]\nstarmap = \"jobs.toml\"\n"
    ));
    setup.write(
        "jobs.toml",
        "[variables.KEY]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://shop/stripe/key\" }\n",
    );

    let asks = setup.refused(&[]);
    let (_, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(
        asks,
        [
            "jobs, nothing granted before, asks to run outside the sandbox, with everything your account can reach"
        ]
    );
    assert_eq!(
        document["message"].as_str().unwrap(),
        format!(
            "the repository \"app\" (\"{}\") asks for access that only a person can grant, so mxv started, stopped and ran nothing: jobs would run outside the sandbox, with everything your account can reach; jobs, outside the sandbox, reads KEY from \"op://shop/stripe/key\" in 1password",
            setup.root().join("app").display()
        )
    );
    assert_eq!(
        document["recovery"]["then"]["call"],
        "mxv up --workspace triage"
    );
}

#[test]
fn the_callers_environment_cannot_make_a_write_routine() {
    let setup = Setup::new(TWO);
    setup.write(".gitignore", "node_modules/\n");
    let rules = setup.root().join("rules");
    fs::write(&rules, "target/\n").unwrap();
    let rules = rules.display().to_string();
    let config = setup.root().join("gitconfig");
    fs::write(&config, format!("[core]\n\texcludesFile = {rules}\n")).unwrap();
    let config = config.display().to_string();
    let other = setup.root().join("other");
    fs::create_dir(&other).unwrap();
    git(&other, &["init", "--quiet"]);
    fs::write(other.join(".git/info/exclude"), "target/\n").unwrap();
    let other = other.join(".git").display().to_string();

    for variables in [
        vec![],
        vec![("GIT_CONFIG_GLOBAL", config.as_str())],
        vec![
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.excludesFile"),
            ("GIT_CONFIG_VALUE_0", rules.as_str()),
        ],
        vec![("GIT_DIR", other.as_str())],
    ] {
        assert_eq!(
            setup.refused(&variables),
            ["api, nothing granted before, asks to write to \"target\" in its checkout"],
            "{variables:?}"
        );
    }
}

#[test]
fn the_list_counts_routine_access_and_verbose_prints_it() {
    let setup = Setup::new(TWO);
    let source = setup.root().join("app").display().to_string();

    assert_eq!(
        setup.text(&["grant", "--list", "triage"]).trim_end(),
        "No repository waits for a person's grant of permissions or secrets.\n3 routine permissions need no yes; add --verbose to list them."
    );
    assert_eq!(
        setup
            .text(&["grant", "--list", "--verbose", "triage"])
            .trim_end(),
        format!(
            "No repository waits for a person's grant of permissions or secrets.\n\nRepository \"app\" (\"{source}\"), workspace triage\n\nRoutine, needs no yes:\n  api:\n    write to \"target\" in its checkout\n  web:\n    write to \"web/node_modules/.vite\" in its checkout\n    connect to api"
        )
    );
    let (exit, document) = setup.json(&["grant", "--list"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["repositories"], serde_json::json!([]));
    assert_eq!(document["data"]["routine"][0]["units"][1]["unit"], "web");

    let (exit, document) = setup.json(&["grant", "--all", "--verbose"]);
    assert_eq!(exit, 2, "{document}");
}

#[test]
fn a_person_types_d_reads_every_detail_and_answers_the_same_question() {
    let setup = Setup::new(&format!(
        "{TWO}\n[processes.jobs]\nargv = [\"sleep\", \"60\"]\n"
    ));
    let question = "\"app\" asks for access that leaves its workspace:\n\n  jobs would run outside the sandbox, with everything your account can reach\n\n3 routine permissions inside the workspace need no yes.\nA yes covers every workspace that contains \"app\", later ones too.\nType d for details.\nGrant this? [y/N] ";

    let no = setup.typed(&["grant", "triage"], &["d", "n"]);

    assert_eq!(no.matches(question).count(), 2, "{no}");
    assert_eq!(no.matches("Routine, needs no yes:\n").count(), 1, "{no}");
    assert!(no.contains("\n    connect to api\n"), "{no}");
    assert!(setup.grant_files().is_empty());

    let yes = setup.typed(&["grant", "triage"], &["d", "y"]);

    let files = setup.grant_files();
    assert_eq!(files.len(), 1, "{yes}");
    let grant = read(&files[0]);
    assert_eq!(
        grant["apps"],
        serde_json::json!({"jobs": {"unsandboxed": true}})
    );
}

/// Returns the JSON document in the file at `path`.
fn read(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}
