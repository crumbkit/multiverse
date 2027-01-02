//! Consolidated workspace lifecycle, archive, clean, sweep, and disk integration tests.

#![cfg(test)]

#[path = "support/driver.rs"]
mod driver;
#[path = "support/held_lock.rs"]
mod held_lock;
#[path = "support/secret_origins.rs"]
mod secret_origins;
#[path = "support/ssh.rs"]
mod ssh;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

#[path = "workspaces_suite/archive.rs"]
mod archive;
#[path = "workspaces_suite/archive_steps.rs"]
mod archive_steps;
#[path = "workspaces_suite/clean_all.rs"]
mod clean_all;
#[path = "workspaces_suite/disk.rs"]
mod disk;
#[path = "workspaces_suite/from.rs"]
mod from;
#[path = "workspaces_suite/journey.rs"]
mod journey;
#[path = "workspaces_suite/list_page.rs"]
mod list_page;
#[path = "workspaces_suite/misplaced.rs"]
mod misplaced;
#[path = "workspaces_suite/multirepo.rs"]
mod multirepo;
#[path = "workspaces_suite/orphans.rs"]
mod orphans;
#[path = "workspaces_suite/reclaim.rs"]
mod reclaim;
#[path = "workspaces_suite/remove_steps.rs"]
mod remove_steps;
#[path = "workspaces_suite/result_steps.rs"]
mod result_steps;
#[path = "workspaces_suite/resume.rs"]
mod resume;
#[path = "workspaces_suite/starts.rs"]
mod starts;
#[path = "workspaces_suite/sweep.rs"]
mod sweep;
#[path = "workspaces_suite/workspaces.rs"]
mod workspaces;
