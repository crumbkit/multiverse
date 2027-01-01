//! Consolidated process lifecycle, run, grants, prompts, and secrets integration tests.

#![cfg(test)]

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/driver.rs"]
#[expect(dead_code, reason = "shared with workspaces_suite")]
mod driver;
#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/held_lock.rs"]
mod held_lock;
#[path = "support/listen.rs"]
mod listen;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

#[path = "processes_suite/cut_off_start.rs"]
mod cut_off_start;
#[path = "processes_suite/forward.rs"]
mod forward;
#[path = "processes_suite/grant_questions.rs"]
mod grant_questions;
#[path = "processes_suite/grants.rs"]
mod grants;
#[path = "processes_suite/preflight.rs"]
mod preflight;
#[path = "processes_suite/processes.rs"]
mod processes;
#[path = "processes_suite/prompts.rs"]
mod prompts;
#[path = "processes_suite/run.rs"]
mod run;
#[path = "processes_suite/run_steps.rs"]
mod run_steps;
#[path = "processes_suite/secrets.rs"]
mod secrets;
#[path = "processes_suite/secrets_before_builds.rs"]
mod secrets_before_builds;
#[path = "processes_suite/task_secrets.rs"]
mod task_secrets;
