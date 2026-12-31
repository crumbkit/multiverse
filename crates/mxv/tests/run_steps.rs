//! End-to-end tests of the next steps of a refused or failed `mxv up`,
//! `restart`, `run`, `exec`, `ports reset` and `add`, for the states in
//! which a failure can arise without docker. Each test provokes the
//! failure, makes the repair that a step names, runs the step as it prints,
//! from outside the workspace, and goes on until the refused command has
//! done its work.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write, move and delete the files that a person would"
)]

#[path = "support/driver.rs"]
#[expect(dead_code, reason = "the driver also serves the tests of other verbs")]
mod driver;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/listen.rs"]
mod listen;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "these tests wait for the question before they answer, which the snapshot harness cannot do"
)]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::ops::{Deref, DerefMut};
use std::os::unix::fs::PermissionsExt as _;

use serde_json::Value;
use snapbox::cmd::Command;

use crate::driver::{Setup, for_a_person, line, lines, read_json, repair, write};
use crate::support::{PATH, git};
use crate::test_ports::PortBlock;

const UP: &[&str] = &["up", "-w", "triage"];

/// What a step that starts or stops units says about a container.
const CONTAINER: &str =
    "a container that the command stops or starts loses what it holds outside a named volume";

/// The process `web`, which is ready once it prints `ready`.
const WEB: &str = "[processes.web]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\n";

/// The workspace `triage`, whose units stop when the test ends, with host
/// ports that no other test uses.
struct Units {
    setup: Setup,
    ports: PortBlock,
}

impl Deref for Units {
    type Target = Setup;

    fn deref(&self) -> &Setup {
        &self.setup
    }
}

impl DerefMut for Units {
    fn deref_mut(&mut self) -> &mut Setup {
        &mut self.setup
    }
}

impl Drop for Units {
    fn drop(&mut self) {
        let _ = self.run(&["down", "-w", "triage"]);
    }
}

impl Units {
    /// Returns the workspace, whose checkout has `manifest` as its
    /// `mxv.toml`.
    fn new(manifest: &str) -> Self {
        let units = Self {
            setup: Setup::new(),
            ports: PortBlock::claim(),
        };
        let config = units.root().join("config/mxv/config.toml");
        write(&config, &units.ports.config_line());
        units.declare(manifest);
        units
    }

    /// Writes `manifest` as the `mxv.toml` of the checkout.
    fn declare(&self, manifest: &str) {
        write(&self.checkout().join("mxv.toml"), manifest);
    }

    /// Returns the state of the unit `unit`.
    fn state(&self, unit: &str) -> String {
        let (_, document) = self.run(&["status", "-w", "triage"]);
        let row = document["data"].as_array().into_iter().flatten();
        let row = row.into_iter().find(|row| row["name"] == unit);
        row.map_or_else(String::new, |row| row["state"].as_str().unwrap().to_owned())
    }

    /// Returns the host port that the workspace holds for `port`.
    fn port(&self, port: &str) -> u16 {
        let port = &read_json(&self.record())["ports"][port];
        u16::try_from(port.as_u64().unwrap()).unwrap()
    }

    /// Puts the executable `name` with `body` first on the `PATH` of each
    /// run.
    fn program(&mut self, name: &str, body: &str) {
        let bin = self.root().join("bin");
        write(&bin.join(name), &format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        self.path = format!("{}:{PATH}", bin.display());
    }

    /// Runs `mxv` with `args` without the grant that a person would give,
    /// which fails with `code`, and returns its steps.
    fn ungranted(&self, args: &[&str], code: &str) -> Vec<Value> {
        let output = self.output(&[args, &["--json"]].concat());
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(document["code"], code, "{document}");
        crate::driver::steps(&document)
    }
}

#[test]
fn a_unit_that_exits_shows_its_log_and_starts_once_its_cause_is_fixed() {
    let units = Units::new(
        "[processes.web]\nargv = [\"sh\", \"-c\", \"echo cannot bind; exit 4\"]\nready = { log = \"^ready$\" }\n",
    );

    let steps = units.refused(UP, "mxv::process::exited");

    assert_eq!(lines(&steps), ["mxv logs --workspace triage web", "retry"]);
    let words: Vec<&str> = line(&steps[0]).split(' ').skip(1).collect();
    let output = units.output(&words);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "cannot bind\n");
    units.declare(WEB);
    units.follow(&steps[1], UP);
    assert_eq!(units.state("web"), "running");
}

#[test]
fn a_unit_that_is_not_ready_in_time_shows_its_log_and_keeps_the_units_that_the_caller_named() {
    let units = Units::new(&format!(
        "{}[processes.idle]\nargv = [\"sleep\", \"60\"]\nready = {{ log = \"^ready$\", timeout_seconds = 1 }}\n",
        WEB
    ));
    let up = &["up", "-w", "triage", "idle"];

    let steps = units.refused(up, "mxv::process::not_ready");

    assert_eq!(lines(&steps), ["mxv logs --workspace triage idle", "retry"]);
    units.declare(&format!(
        "{WEB}[processes.idle]\nargv = [\"sleep\", \"60\"]\n"
    ));
    units.follow(&steps[1], up);
    assert_eq!(units.state("idle"), "running");
    assert_eq!(units.state("web"), "stopped");
}

#[test]
fn a_unit_that_listens_on_another_port_than_its_own_is_told_before_the_other_program() {
    let units = Units::new(
        "ports = [\"api\"]\n[processes.web]\nargv = [\"sh\", \"-c\", \"touch started; exec sleep 60\"]\nports = { PORT = \"api\" }\nlisten = \"api\"\nready = { timeout_seconds = 20 }\n",
    );
    let started = units.checkout().join("started");
    let document = std::thread::scope(|scope| {
        let up = scope.spawn(|| units.run(UP).1);
        while !started.exists() && !up.is_finished() {
            std::thread::yield_now();
        }
        // The test is the other program.
        let _listener = TcpListener::bind((Ipv4Addr::LOCALHOST, units.port("api"))).unwrap();
        up.join().unwrap()
    });

    assert_eq!(
        document["code"], "mxv::process::foreign_listener",
        "{document}"
    );
    let steps = crate::driver::steps(&document);
    assert_eq!(
        lines(&steps),
        ["mxv logs --workspace triage web", "retry", "retry"]
    );
    assert!(repair(&steps[1]).contains("make web listen on the port that it receives"));
    let pid = std::process::id();
    assert!(
        repair(&steps[2]).contains(&format!("`ps -p {pid}`")),
        "{steps:?}"
    );
    units.declare(WEB);
    units.follow(&steps[1], UP);
}

#[test]
fn a_build_that_fails_or_cannot_start_runs_again_once_it_is_fixed() {
    for (build, code) in [
        ("[\"false\"]", "mxv::build::failed"),
        ("[\"no-such-program\"]", "mxv::build::unstartable"),
    ] {
        let units = Units::new(&format!("{WEB}build = {build}\n"));

        let steps = units.refused(UP, code);

        assert_eq!(lines(&steps), ["retry"], "{code}");
        units.declare(&format!("{WEB}build = [\"true\"]\n"));
        units.follow(&steps[0], UP);
    }
}

#[test]
fn a_workspace_without_a_manifest_reads_the_one_that_either_step_writes() {
    for at in 0..2 {
        let units = Units::new("");
        fs::remove_file(units.checkout().join("mxv.toml")).unwrap();

        let steps = units.refused(UP, "mxv::manifest::not_found");

        assert_eq!(lines(&steps), ["retry", "retry"]);
        let checkout = units.checkout().join("mxv.toml");
        let workspace = units.workspace().join("mxv.toml");
        let file = [&checkout, &workspace][at];
        assert!(
            repair(&steps[at]).contains(file.parent().unwrap().to_str().unwrap()),
            "{steps:?}"
        );
        write(file, WEB);
        units.follow(&steps[at], UP);
    }
}

#[test]
fn a_manifest_that_cannot_be_used_is_fixed_as_its_step_says() {
    let starmap = |file: &str| format!("{WEB}starmap = \"{file}\"\n");
    for (broken, code, says) in [
        (
            format!("{WEB}prots = 1\n"),
            "mxv::manifest::unknown_key",
            "rename `prots` in ",
        ),
        (
            WEB.replace("web", "Web"),
            "mxv::manifest::unit_name",
            "rename the unit ",
        ),
        (
            format!("{WEB}depends_on = [\"gone\"]\n"),
            "mxv::manifest::invalid",
            "that the message names",
        ),
        (
            starmap("gone.toml"),
            "mxv::manifest::starmap_file",
            "create the regular file `gone.toml` below",
        ),
        (
            format!("{WEB}env = {{ PATH = \"/bin\" }}\n"),
            "mxv::manifest::unrunnable",
            "that the message names",
        ),
    ] {
        let units = Units::new(&broken);

        let mut steps = units.refused(UP, code);
        // The keys of the file are a question only when one is unknown, and
        // mxv prints them while the file is still broken.
        if code == "mxv::manifest::unknown_key" {
            let schema = steps.pop().unwrap();
            assert_eq!(line(&schema), "mxv schemas show mxv/manifest/v1");
            let (exit, shown) = units.take(&schema, UP, &[]);
            assert_eq!(exit, 0, "{shown}");
            let keys = &shown["data"][0]["schema"]["properties"]["processes"];
            assert!(keys["additionalProperties"]["properties"]["argv"].is_object());
        }

        assert!(repair(&steps[0]).contains(says), "{code}: {steps:?}");
        assert!(steps.iter().all(|step| line(step) == "retry"), "{steps:?}");
        units.declare(WEB);
        units.follow(&steps[0], UP);
    }
}

#[test]
fn a_starmap_file_that_does_not_parse_is_fixed_at_the_line_that_the_message_names() {
    let units = Units::new(WEB);
    let file = units.checkout().join("starmap.toml");
    write(&file, "not toml\n");

    let steps = units.refused(UP, "mxv::manifest::starmap_invalid");

    assert_eq!(lines(&steps), ["retry"]);
    assert!(repair(&steps[0]).contains("`starmap.toml` at each line"));
    fs::remove_file(&file).unwrap();
    units.follow(&steps[0], UP);
}

/// Returns the table of the required variable `name` in a starmap file, with
/// `source` as the lines that say where its value comes from.
fn variable(name: &str, show: &str, source: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"A value of web.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"{show}\"\n{source}\n"
    )
}

#[test]
fn a_command_that_needs_a_port_which_the_workspace_does_not_hold_yet_runs_after_the_step() {
    let units = Units::new(WEB);
    units.done(UP);
    // The manifest gains a unit with a port, and `web` a bind to it.
    units.declare(&format!(
        "ports = [\"http\"]\n{WEB}\n[processes.api]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nports = {{ PORT = \"http\" }}\nlisten = \"http\"\nready = {{ log = \"^ready$\" }}\n",
    ));
    let bind = "source = \"provided\"\nbind = { provided = \"multiverse/url\", app = \"api\" }";
    let spec = variable("API_URL", "shown", bind);
    write(&units.checkout().join("starmap.toml"), &spec);
    let exec = &["exec", "-w", "triage", "web", "--", "true"];

    let (exit, text) = units.run_text(exec);

    assert_eq!(exit, 1, "{text}");
    assert!(text.contains("mxv::manifest::unrunnable"), "{text}");
    assert!(text.contains("`mxv up --workspace triage`"), "{text}");
    assert!(text.contains(CONTAINER), "{text}");
    units.done(&["up", "--workspace", "triage"]);
    assert_eq!(units.run_text(exec).0, 0);
}

#[test]
fn a_unit_that_does_not_run_is_started_before_a_command_in_its_context() {
    let units = Units::new(WEB);
    let exec = &["exec", "-w", "triage", "web", "--", "true"];
    let (exit, text) = units.run_text(exec);
    assert_eq!(exit, 1, "{text}");
    assert!(text.contains("mxv up --workspace triage web"), "{text}");
    units.done(&["up", "--workspace", "triage", "web"]);
    assert_eq!(units.run_text(exec).0, 0);
}

#[test]
fn a_command_whose_program_is_not_there_runs_once_it_is_installed() {
    let mut units = Units::new(WEB);
    let exec = &["exec", "-w", "triage", "--", "greet"];
    let (exit, text) = units.run_text(exec);
    assert_eq!(exit, 1, "{text}");
    assert!(
        text.contains("exists on the PATH that mxv gives it, such as by installing it, then run"),
        "{text}"
    );
    units.program("greet", "exit 0");
    assert_eq!(units.run_text(exec).0, 0);
}

#[test]
fn a_port_that_another_program_holds_is_reset_and_the_unit_starts() {
    let units = Units::new(
        "ports = [\"api\"]\n[processes.web]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nports = { PORT = \"api\" }\nlisten = \"api\"\nready = { log = \"^ready$\" }\n",
    );
    units.done(UP);
    units.done(&["down", "-w", "triage"]);
    let port = units.port("api");
    let _holder = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();

    let steps = units.refused(UP, "mxv::port::taken");

    assert_eq!(lines(&steps), ["mxv ports reset --workspace triage api"]);
    units.follow(&steps[0], UP);
    assert_ne!(units.port("api"), port);
}

#[test]
fn a_unit_that_listens_on_the_port_of_another_one_is_changed_before_it_is_stopped() {
    let api = format!(
        "ports = [\"api\"]\n[processes.api]\nargv = [{:?}]\nports = {{ PORT = \"api\" }}\nlisten = \"api\"\n\n",
        listen::listen()
    );
    let units = Units::new(&format!("{api}{WEB}"));
    let web = &["up", "-w", "triage", "web"];
    units.done(web);
    units.done(&["down", "-w", "triage"]);
    let port = units.port("api");
    // `web` ignores its own ports and takes the one of `api`.
    let taker = format!("PORT={port} exec {}", listen::listen());
    units.declare(&format!("{api}{}", WEB.replace("exec sleep 60", &taker)));
    units.done(web);
    while std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
        std::thread::yield_now();
    }
    let up = &["up", "-w", "triage"];

    let steps = units.refused(up, "mxv::port::taken");

    assert_eq!(lines(&steps), ["mxv down --workspace triage web", "retry"]);
    let text = repair(&steps[0]);
    assert!(
        text.starts_with("make web listen on the port that it receives"),
        "{text}"
    );
    assert!(text.ends_with(CONTAINER), "{text}");
    units.declare(&format!("{api}{WEB}"));
    let (exit, document) = units.take(&steps[0], up, &[]);
    assert_eq!(exit, 0, "{document}");
    units.follow(&steps[1], up);
    assert_eq!(units.state("api"), "running");
    assert_eq!(units.state("web"), "running");
}

#[test]
fn running_units_are_stopped_before_a_command_that_needs_them_stopped() {
    let source = |units: &Units| units.source().to_str().unwrap().to_owned();
    for at in 0..3 {
        let units = Units::new(WEB);
        git(&units.checkout(), &["add", "mxv.toml"]);
        git(&units.checkout(), &["commit", "--quiet", "-m", "Units"]);
        run_push(&units);
        units.done(UP);
        let repo = source(&units);
        let commands: [&[&str]; 3] = [
            &["remove", "triage", "--yes"],
            &["add", "-w", "triage", "--repo", &repo, "--as", "second"],
            &["ports", "reset", "-w", "triage"],
        ];

        let steps = units.refused(commands[at], "mxv::workspace::running");

        assert_eq!(lines(&steps), ["mxv down --workspace triage"]);
        assert_eq!(repair(&steps[0]), CONTAINER);
        units.follow(&steps[0], commands[at]);
    }
}

/// Pushes the branch of the workspace's checkout.
fn run_push(units: &Units) {
    git(&units.checkout(), &["push", "--quiet", "origin", "HEAD"]);
}

#[test]
fn a_unit_that_others_need_stops_with_them() {
    let units = Units::new(&format!(
        "{WEB}\n[processes.api]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = {{ log = \"^ready$\" }}\ndepends_on = [\"web\"]\n"
    ));
    units.done(UP);
    let down = &["down", "-w", "triage", "web"];
    let (exit, document) = units.run(down);
    assert_eq!(exit, 1, "{document}");
    let failure = &document["failures"][0];
    assert_eq!(failure["code"], "mxv::process::still_needed", "{document}");
    let steps = crate::driver::steps(failure);
    assert_eq!(lines(&steps), ["mxv down --workspace triage api web"]);
    units.follow(&steps[0], down);
    assert_eq!(units.state("web"), "stopped");
}

#[test]
fn a_name_that_the_workspace_does_not_know_is_looked_up_from_outside_it() {
    let units = Units::new(WEB);
    for (args, code, shows) in [
        (
            &["up", "-w", "triage", "wbe"][..],
            "mxv::process::not_found",
            "mxv status --workspace triage",
        ),
        (
            &["ports", "reset", "-w", "triage", "htpt"],
            "mxv::port::not_found",
            "mxv show triage",
        ),
        (&["up"], "mxv::workspace::not_current", "mxv list"),
    ] {
        let steps = units.refused(args, code);
        assert_eq!(lines(&steps), [shows]);
        let (exit, document) = units.take(&steps[0], args, &[]);
        assert_eq!(exit, 0, "{document}");
    }
}

#[test]
fn only_a_person_grants_and_the_step_keeps_the_verb_and_the_units_of_the_caller() {
    for (args, step) in [
        (&["up", "-w", "triage"][..], "mxv up --workspace triage"),
        (
            &["up", "-w", "triage", "web"],
            "mxv up --workspace triage web",
        ),
        (
            &["restart", "-w", "triage", "web"],
            "mxv restart --workspace triage web",
        ),
    ] {
        let units = Units::new(WEB);

        let steps = units.ungranted(args, "mxv::permissions::not_granted");

        assert_eq!(lines(&steps), [step, "mxv grant --list"]);
        for_a_person(&steps[0]);
        for named in [
            "let a person",
            "the repository \"app\"",
            "in every workspace that contains that repository, later ones included",
            "starts the units in the workspace triage",
            "and to let mxv read each secret that its question names",
        ] {
            assert!(repair(&steps[0]).contains(named), "{steps:?}");
        }
        let (exit, document) = units.take(&steps[1], args, &[]);
        assert_eq!(exit, 0, "{document}");
        // The list grants nothing.
        units.ungranted(args, "mxv::permissions::not_granted");
        let (exit, document) = units.take(&steps[0], args, &[]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(units.state("web"), "running");
    }
}

#[test]
fn a_secret_that_no_person_granted_is_granted_only_at_a_terminal() {
    let units = Units::new(WEB);
    let bind = "source = \"secret\"\nbind = { one-password = \"op://acme/api/token\" }";
    let spec = variable("API_TOKEN", "withheld", bind);
    write(&units.checkout().join("starmap.toml"), &spec);
    let (exit, document) = units.run(UP);
    assert_eq!(exit, 1, "{document}");
    let failure = &document["failures"][0];
    assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
    let steps = crate::driver::steps(failure);
    assert_eq!(
        lines(&steps),
        ["mxv up --workspace triage web", "mxv grant --list"]
    );
    for_a_person(&steps[0]);
    let (exit, listed) = units.take(&steps[1], UP, &[]);
    assert_eq!(exit, 0, "{listed}");
    let secret = &listed["data"]["repositories"][0]["secrets"][0];
    assert_eq!(secret["variable"], "API_TOKEN", "{listed}");
    let text = repair(&steps[0]);
    for named in [
        "API_TOKEN",
        "1password",
        "for the unit web, in every workspace that contains its repository, later ones included, or in the workspace triage only when the unit belongs to that workspace itself",
        "the workspace triage",
    ] {
        assert!(text.contains(named), "{text}");
    }
    assert!(!text.contains("op://"), "{text}");
}

#[test]
fn a_server_that_is_not_installed_starts_once_it_is_on_path() {
    let mut units =
        Units::new("[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n");

    let steps = units.refused(UP, "mxv::service::binary_missing");

    assert_eq!(lines(&steps), ["retry"]);
    assert!(repair(&steps[0]).contains("install redis-server as the message says"));
    // The next refusal shows that mxv then runs the program that it found.
    units.program("redis-server", "echo 'Redis server v=1.0.0 sha=0:0'");
    let steps = units.refused(UP, "mxv::service::binary_too_old");
    assert_eq!(lines(&steps), ["retry"]);
}

#[test]
fn an_extension_that_postgresql_lacks_is_created_once_it_is_installed() {
    let mut units = Units::new(
        "[service.db]\nkind = \"postgres\"\nextensions = [\"vector\"]\nenv = { DATABASE_URL = \"{url}\" }\n[tasks.plain]\nargv = [\"echo\", \"ran\"]\ngate = false\n[tasks.needy]\nargv = [\"echo\", \"ran\"]\ngate = false\nneeds = [\"db\"]\n",
    );
    let share = units.root().join("share");
    // The fake server exits at once, so an `up` that gets past the plan
    // fails there.
    units.program(
        "initdb",
        &format!("echo 'share_path={}' >&2", share.display()),
    );
    units.program("psql", "exit 1");
    units.program(
        "postgres",
        "[ \"$1\" = --version ] && echo 'postgres (PostgreSQL) 18.1'",
    );

    let steps = units.refused(UP, "mxv::service::extension_missing");

    assert_eq!(lines(&steps), ["retry"]);
    assert!(
        repair(&steps[0])
            .starts_with("install the extension that the message names for that PostgreSQL")
    );
    assert_eq!(units.state("mxv-postgres"), "stopped");
    // Only a task that needs the service is refused.
    let run = |task| units.output(&["run", "-w", "triage", task]);
    let plain = run("plain");
    assert!(plain.status.success(), "{plain:?}");
    assert_eq!(plain.stdout, b"ran\n");
    let needy = run("needy");
    let refused = String::from_utf8_lossy(&needy.stderr).into_owned();
    assert!(!needy.status.success() && needy.stdout.is_empty());
    assert!(
        refused.contains("mxv::service::extension_missing"),
        "{refused}"
    );
    write(&share.join("extension/vector.control"), "");
    let (_, document) = units.take(&steps[0], UP, &[]);
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
}

#[test]
fn a_cluster_of_another_postgresql_stays_until_a_person_moves_it_away() {
    let mut units = Units::new("[service.db]\nkind = \"postgres\"\n");
    for program in ["initdb", "psql"] {
        units.program(program, "exit 1");
    }
    units.program("postgres", "echo 'postgres (PostgreSQL) 18.1'");
    let id = read_json(&units.record())["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cluster = units
        .root()
        .join("data/mxv/services")
        .join(id)
        .join("postgres");
    write(&cluster.join("PG_VERSION"), "17\n");

    let (_, document) = units.run(UP);
    assert_eq!(document["code"], "mxv::postgres::cluster_version");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("changed nothing in the cluster"));
    for order in ["delete", "mxv remove", "mxv up", "mxv down"] {
        assert!(!message.contains(order), "{message}");
    }
    let steps = crate::driver::steps(&document);
    assert_eq!(
        lines(&steps),
        ["retry", "mxv up --workspace triage", "mxv remove triage"]
    );
    for_a_person(&steps[1]);
    for_a_person(&steps[2]);
    assert!(repair(&steps[2]).contains("service data"));
    // With the cluster's own version on PATH, the plan passes the check.
    units.program("postgres", "echo 'postgres (PostgreSQL) 17.2'");
    let (_, document) = units.take(&steps[0], UP, &[]);
    assert_ne!(
        document["code"], "mxv::postgres::cluster_version",
        "{document}"
    );
    // So it does once the cluster is away, which keeps its files.
    units.program("postgres", "echo 'postgres (PostgreSQL) 18.1'");
    let moved = units.moved(&cluster);
    let (_, document) = units.run(UP);
    assert_ne!(
        document["code"], "mxv::postgres::cluster_version",
        "{document}"
    );
    assert!(moved.join("PG_VERSION").exists());
    // A cluster without its version file is unreadable.
    fs::remove_dir_all(&cluster).ok();
    write(&cluster.join("base"), "");
    let steps = units.refused(UP, "mxv::postgres::cluster_unreadable");
    assert_eq!(lines(&steps), ["retry", "mxv up --workspace triage"]);
    assert!(repair(&steps[0]).contains("put it back"));
}

#[test]
fn docker_volumes_are_copied_out_before_a_person_removes_them_with_the_workspace() {
    let mut units = with_volume();
    let remove = &["remove", "triage", "--yes"];

    let steps = units.refused(remove, "mxv::workspace::volumes");

    assert_eq!(
        lines(&steps),
        [
            "mxv remove triage --delete-volumes --dry-run",
            "mxv remove triage --delete-volumes",
        ]
    );
    for_a_person(&steps[1]);
    assert!(repair(&steps[1]).contains("its docker volumes with the data in them"));
    let volumes = units.root().join("volumes");
    let (exit, document) = units.take(&steps[0], remove, &[]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(fs::read_dir(&volumes).unwrap().count(), 1);
    units.follow(&steps[1], remove);
    assert_eq!(fs::read_dir(&volumes).unwrap().count(), 0);
    units.path = PATH.to_owned();
}

/// Returns 16 hex digits of the 64-bit FNV-1a hash of `text`, which phase
/// puts in the name of each docker volume of the workspace whose stable id
/// is `text`.
fn volume_hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Returns the workspace `triage` with one docker volume, which a fake
/// docker keeps as a file that holds the workspace's stable id.
fn with_volume() -> Units {
    let mut units = Units::new(WEB);
    git(&units.checkout(), &["add", "mxv.toml"]);
    git(&units.checkout(), &["commit", "--quiet", "-m", "Units"]);
    run_push(&units);
    let id = read_json(&units.record())["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let root = units.root();
    let volumes = root.join("volumes");
    write(
        &volumes.join(format!("phase-{}.data", volume_hash(&id))),
        &id,
    );
    write(&root.join("state/mxv/runs/triage/.containers"), "");
    let script = r#"cd 'VOLUMES' || exit 1
for last; do :; done
case "$1 $2" in
'volume ls')
  for volume in *; do
    [ -e "$volume" ] || continue
    id=$(cat "$volume")
    if [ "$3" = --quiet ]; then
      case "$*" in *"workspace-id=$id"*) echo "$volume" ;; esac
    else
      printf '%s\t%s\t%s\n' "$volume" "$id" "RUNS/$id.json"
    fi
  done ;;
'volume inspect')
  [ -e "$last" ] || { echo "Error response from daemon: get $last: no such volume" >&2; exit 1; }
  id=$(cat "$last")
  printf '{"mxv.volume":"%s","mxv.workspace-id":"%s","mxv.run-record":"%s"}\n' "${last#*.}" "$id" "RUNS/$id.json" ;;
'volume rm') rm -- "$last" && echo "$last" ;;
'volume create') printf '%s' 'ID' > "$last" ;;
'run --rm') cat "${4%%:*}" > "${6%%:*}" ;;
'container ls') ;;
version*) echo 29.1.0 ;;
*) exit 1 ;;
esac"#
        .replace("'ID'", &format!("'{id}'"))
        .replace("VOLUMES", volumes.to_str().unwrap())
        .replace("RUNS", root.join("state/mxv/phase/runs").to_str().unwrap());
    units.program("docker", &script);
    units
}

#[test]
fn a_checkout_that_a_unit_names_is_added_to_the_workspace_that_the_caller_named() {
    let units = Units::new(&format!("{WEB}depends_on = [\"ledger/api\"]\n"));

    let steps = units.refused(UP, "mxv::manifest::no_checkout");

    let step = "mxv add --workspace triage --repo <PATH|ORIGIN> --as ledger";
    assert_eq!(lines(&steps), [step]);
    let source = units.source();
    // The ledger that the test adds declares the unit that `web` needs.
    let ledger = WEB.replace("web", "api");
    write(&source.join("mxv.toml"), &ledger);
    git(&source, &["add", "mxv.toml"]);
    git(&source, &["commit", "--quiet", "-m", "Ledger"]);
    git(&source, &["push", "--quiet", "origin", "HEAD:main"]);
    let repo = source.to_str().unwrap();
    let (exit, document) = units.take(&steps[0], UP, &[("<PATH|ORIGIN>", repo)]);
    assert_eq!(exit, 0, "{document}");
    units.done(UP);
}

#[test]
fn a_volume_that_an_add_renames_is_copied_before_a_person_deletes_the_old_one() {
    let units = with_volume();
    units.declare(
        "ports = [\"web\"]\n[containers.web]\nimage = \"busybox:1.37.0\"\nports = { 80 = \"web\" }\nvolumes = { data = \"/srv\" }\n",
    );
    let repo = units.source();
    let add = &[
        "add",
        "-w",
        "triage",
        "--repo",
        repo.to_str().unwrap(),
        "--as",
        "second",
    ];
    let volumes = units.root().join("volumes");

    let steps = units.refused(add, "mxv::volume::renamed");

    let [copy, person] = &steps[..] else {
        panic!("{steps:?}")
    };
    let commands = |text: &str| -> Vec<String> {
        text.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    };
    let run = |line: &str| {
        let command = Command::new("sh").args(["-c", line]);
        let output = units.with_variables(command, &units.path).output().unwrap();
        assert!(output.status.success(), "{line}: {output:?}");
    };
    for line in commands(copy["text"].as_str().unwrap()) {
        run(&line);
    }
    // Both volumes are there, so nothing is lost, and mxv still refuses.
    assert_eq!(fs::read_dir(&volumes).unwrap().count(), 2);
    units.refused(add, "mxv::volume::renamed");
    for_a_person(person);
    assert_eq!(
        line(person),
        format!(
            "mxv add --workspace triage --repo {} --as second",
            repo.display()
        )
    );
    let deletions = commands(repair(person));
    assert!(
        deletions[0].starts_with("docker volume rm phase-"),
        "{deletions:?}"
    );
    run(&deletions[0]);
    // The add asks no question, so the person's command runs as it is.
    let words: Vec<&str> = line(person).split(' ').skip(1).collect();
    units.done(&words);
    let left = fs::read_dir(&volumes).unwrap().next().unwrap().unwrap();
    assert!(left.file_name().to_str().unwrap().ends_with(".app-data"));
}
