//! Consolidated CLI, completion, conventions, docs, quoting, shell, skill, and usage integration tests.

#![cfg(test)]

#[path = "support/fixture.rs"]
mod fixture;
#[path = "support/git.rs"]
mod support;

#[path = "cli_suite/command_lines.rs"]
mod command_lines;
#[path = "cli_suite/completion.rs"]
mod completion;
#[path = "cli_suite/conventions.rs"]
mod conventions;
#[path = "cli_suite/docs.rs"]
mod docs;
#[cfg(unix)]
#[path = "cli_suite/enter.rs"]
mod enter;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "cli_suite/no_color.rs"]
mod no_color;
#[path = "cli_suite/quoted.rs"]
mod quoted;
#[cfg(unix)]
#[path = "cli_suite/shells.rs"]
mod shells;
#[path = "cli_suite/skills.rs"]
mod skills;
#[path = "cli_suite/terminal.rs"]
mod terminal;
#[path = "cli_suite/usage.rs"]
mod usage;
#[path = "cli_suite/verbs.rs"]
mod verbs;
