//! The help record of `mxv`: the groups of its commands, and each command's
//! examples, effects and document.

use crumbkit::commands::COMMANDS_LIST;
use crumbkit::completion::{COMPLETION_CHECK, COMPLETION_INSTALL, COMPLETION_PRINT};
use crumbkit::help::{Effects, Example, Goal, Group, Help, Leaf};
use crumbkit::schemas::{SCHEMAS_LIST, SCHEMAS_SHOW};
use crumbkit_usage::{SELF_FIGURES_LIST, SELF_RUNS_EXPORT, SELF_RUNS_LIST};

use super::SkillsCommand;
use crate::archive::{ARCHIVE, RESTORE};
use crate::clean::CLEAN;
use crate::definition::DEFINITION;
use crate::grants::{GRANT, REVOKE};
use crate::misplaced;
use crate::needs::NEEDS;
use crate::preflight::PREFLIGHT;
use crate::processes::{DOWN, LOGS, PORTS_RESET, RESTART, STATUS, UP};
use crate::proxy::{
    CHECK as PROXY_CHECK, FORWARD_INSTALL, FORWARD_REMOVE, INSTALL as PROXY_INSTALL,
    START as PROXY_START, STATUS as PROXY_STATUS, STOP as PROXY_STOP, TRUST as PROXY_TRUST,
};
use crate::reclaim::{PIN, RECLAIM, UNPIN};
use crate::repair::REPAIR;
use crate::run::RUN;
use crate::sweep::SWEEP;
use crate::verbs::{ADD, CD, LIST, NEW, REMOVE, SHOW};

/// The help record of the `mxv` command.
pub(super) const HELP: Help = Help::new()
    .root_verbs(
        &[
            "new", "add", "list", "show", "cd", "preflight", "up", "down", "restart", "status", "logs",
            "exec", "run", "grant", "revoke", "archive", "restore", "repair", "remove", "clean", "sweep",
            "reclaim", "pin", "unpin", "needs", "definition",
        ],
        "Workspaces are mxv's everyday resource, and people type these verbs many times a day.",
    )
    .groups(&[Group::new(
        &[],
        &[
            Goal::new(
                "Work in a workspace",
                &["new", "add", "list", "show", "cd", "preflight", "needs", "definition"],
            ),
            Goal::new(
                "Run a workspace's app",
                &["up", "down", "restart", "status", "logs", "exec", "run", "ports", "grant", "revoke"],
            ),
            Goal::new("Serve a workspace at a stable name", &["proxy"]),
            Goal::new(
                "Put a workspace away",
                &["archive", "restore", "repair", "remove"],
            ),
            Goal::new("Free disk space", &["clean", "sweep"]),
            Goal::new("Free memory", &["reclaim", "pin", "unpin"]),
            Goal::new("Explore the commands", &["commands", "schemas"]),
            Goal::new("Review how mxv is used", &["self"]),
            Goal::new("Install mxv's skills", &["skills"]),
            Goal::new("Set up shell completion", &["completion"]),
        ],
    )
    .compact()])
    .file_formats(crate::formats::FILE_FORMATS)
    .leaves(&[
        Leaf::new(&["new"])
            .examples(&[
                Example::new(
                    &["triage", "--repo", "github.com/acme/app", "--dry-run"],
                    "Print the workspace that a checkout of the origin github.com/acme/app would get",
                ),
            ])
            .effects(Effects::additive().open_world())
            .refusal_alternatives(misplaced::steps)
            .refusal_hint(misplaced::hint)
            .document(NEW),
        Leaf::new(&["add"])
            .examples(&[Example::new(
                &["-w", "triage", "--repo", "github.com/acme/web", "--dry-run"],
                "Print the checkout that adding the origin github.com/acme/web to the workspace triage would make",
            )])
            .effects(Effects::additive().open_world())
            .document(ADD),
        Leaf::new(&["list"])
            .examples(&[Example::new(&[], "List the first page of workspaces")])
            .effects(Effects::read_only())
            .document(LIST),
        Leaf::new(&["show"])
            .examples(&[Example::new(&["reading-list"], "Show the workspace reading-list")])
            .effects(Effects::read_only())
            .document(SHOW),
        Leaf::new(&["cd"])
            .examples(&[Example::new(&["reading-list"], "Print the directory of the workspace reading-list")])
            .effects(Effects::read_only())
            .document(CD),
        Leaf::new(&["needs"])
            .examples(&[Example::new(
                &["--repo", "harness", "--repo", "dispatcher"],
                "Print what the checkouts harness and dispatcher need from other repositories and what each provides",
            )])
            .effects(Effects::read_only())
            .document(NEEDS),
        Leaf::new(&["definition"])
            .examples(&[Example::new(&["--unit", "server"], "Print the service definition of the unit server of the current checkout")])
            .effects(Effects::read_only())
            .document(DEFINITION),
        Leaf::new(&["preflight"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Run the check of each secret that the manifest of the workspace reading-list declares, and list every sign-in that is needed",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(PREFLIGHT),
        Leaf::new(&["up"])
            .examples(&[Example::new(
                &["-w", "reading-list", "web"],
                "Start the unit web of the workspace reading-list and the units it depends on",
            )])
            .effects(Effects::additive().idempotent().open_world().all_or_none())
            .document(UP),
        Leaf::new(&["down"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Stop every unit of the workspace reading-list",
            )])
            .effects(Effects::destructive().idempotent().per_item())
            .document(DOWN),
        Leaf::new(&["restart"])
            .examples(&[Example::new(
                &["-w", "reading-list", "web"],
                "Stop the unit web of the workspace reading-list and start it again",
            )])
            .effects(Effects::destructive().open_world().all_or_none())
            .document(RESTART),
        Leaf::new(&["status"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Report the state of each unit of the workspace reading-list",
            )])
            .effects(Effects::read_only())
            .refusal_alternatives(misplaced::steps)
            .document(STATUS),
        Leaf::new(&["logs"])
            .examples(&[Example::new(
                &["-w", "reading-list", "web", "--follow"],
                "Print the last lines of the log of web, then each new line",
            )])
            .effects(Effects::read_only())
            .stream(LOGS),
        Leaf::new(&["exec"])
            .examples(&[
            Example::new(
                &["-w", "reading-list", "web", "--", "env"],
                "Print the variables that a command receives in the context of web",
            ),
            Example::new(
                &["-w", "reading-list", "--", "env"],
                "Print the variables that a command receives in the workspace, with no unit running",
            )])
            .effects(Effects::destructive().open_world().all_or_none())
            .passes_on_exit("the command"),
        Leaf::new(&["run"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "List the tasks of the workspace reading-list",
            )])
            .effects(Effects::destructive().open_world().all_or_none())
            .passes_on_exit("the task")
            .document(RUN),
        Leaf::new(&["grant"])
            .examples(&[Example::new(&["--list"], "List the repositories whose units wait for a person's grant")])
            .effects(Effects::additive().idempotent().per_item())
            .document(GRANT),
        Leaf::new(&["revoke"])
            .examples(&[Example::new(&["reading-list", "--yes"], "Remove what a person granted the repository of reading-list")])
            .effects(Effects::destructive().idempotent().per_item())
            .document(REVOKE),
        Leaf::new(&["ports", "reset"])
            .examples(&[Example::new(
                &["-w", "reading-list", "api"],
                "Give the workspace reading-list a new host port for api",
            )])
            .effects(Effects::destructive().all_or_none())
            .document(PORTS_RESET),
        Leaf::new(&["proxy", "status"])
            .examples(&[Example::new(&[], "List the routes and say whether the proxy runs")])
            .effects(Effects::read_only())
            .document(PROXY_STATUS),
        Leaf::new(&["proxy", "start"])
            .examples(&[Example::new(&[], "Start the proxy, or load the current routes into it")])
            .effects(Effects::additive().idempotent().open_world())
            .document(PROXY_START),
        Leaf::new(&["proxy", "stop"])
            .examples(&[Example::new(&[], "Stop the proxy")])
            .effects(Effects::destructive().idempotent())
            .document(PROXY_STOP),
        Leaf::new(&["proxy", "trust"])
            .examples(&[Example::new(
                &[],
                "Install the proxy's local certificate authority in the system trust store",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(PROXY_TRUST),
        Leaf::new(&["proxy", "install"])
            .examples(&[Example::new(
                &[],
                "Start the proxy and trust its certificate authority, which a person at a terminal confirms",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(PROXY_INSTALL),
        Leaf::new(&["proxy", "check"])
            .examples(&[Example::new(
                &[],
                "Say whether Caddy, its addresses, the authority and each extra host name are set up",
            )])
            .effects(Effects::read_only())
            .document(PROXY_CHECK),
        Leaf::new(&["proxy", "forward", "install"])
            .examples(&[Example::new(
                &[],
                "Serve each route's name at ports 80 and 443 on a Mac, so its URL has no port",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(FORWARD_INSTALL),
        Leaf::new(&["proxy", "forward", "remove"])
            .examples(&[Example::new(&[], "Remove the forwarder, so each URL carries the HTTPS port again")])
            .effects(Effects::destructive().idempotent().open_world())
            .document(FORWARD_REMOVE),
        Leaf::new(&["archive"])
            .examples(&[Example::new(
                &["-w", "reading-list", "--dry-run"],
                "Print what archiving the workspace reading-list would do",
            )])
            .effects(Effects::destructive().idempotent())
            .refusal_alternatives(misplaced::steps)
            .document(ARCHIVE),
        Leaf::new(&["restore"])
            .examples(&[Example::new(
                &["sample", "--from-origin", "--dry-run"],
                "Print what restoring the archived workspace sample would do, with its mirrors fetched from origin",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(RESTORE),
        Leaf::new(&["repair"])
            .examples(&[
                Example::new(
                    &["sample", "--dry-run"],
                    "Print what repairing the records of sample would do",
                ),
                Example::new(
                    &["--orphans", "--delete-aside", "--dry-run"],
                    "Print what deleting the archive leftovers that no record names would delete",
                ),
            ])
            .effects(Effects::destructive().idempotent())
            .document(REPAIR),
        Leaf::new(&["remove"])
            .examples(&[Example::new(
                &["reading-list", "--dry-run"],
                "Print what removing the workspace reading-list would delete",
            )])
            .effects(Effects::destructive().idempotent())
            .document(REMOVE),
        Leaf::new(&["clean"])
            .examples(&[Example::new(
                &["--all", "--dry-run"],
                "Print what cleaning every idle workspace would delete",
            )])
            .effects(Effects::destructive().idempotent().per_item())
            .document(CLEAN),
        Leaf::new(&["sweep"])
            .examples(&[Example::new(
                &["--dry-run"],
                "Print which merged workspaces sweeping would archive and the space that this frees",
            )])
            .effects(Effects::destructive().idempotent())
            .document(SWEEP),
        Leaf::new(&["reclaim"])
            .examples(&[Example::new(
                &["--need", "memory=2GiB", "--dry-run"],
                "Print which idle workspaces stopping would free 2 GiB of memory",
            )])
            .effects(Effects::destructive().idempotent().per_item())
            .document(RECLAIM),
        Leaf::new(&["pin"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Keep mxv reclaim from stopping the workspace reading-list",
            )])
            .effects(Effects::additive().idempotent())
            .document(PIN),
        Leaf::new(&["unpin"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Let mxv reclaim stop the workspace reading-list while it is idle",
            )])
            .effects(Effects::additive().idempotent())
            .document(UNPIN),
        Leaf::new(&["commands", "list"])
            .examples(&[Example::new(&[], "List every command")])
            .effects(Effects::read_only())
            .document(COMMANDS_LIST),
        Leaf::new(&["schemas", "list"])
            .examples(&[Example::new(&[], "List every document that mxv prints")])
            .effects(Effects::read_only())
            .document(SCHEMAS_LIST),
        Leaf::new(&["schemas", "show"])
            .examples(&[Example::new(
                &["mxv/schemas-list/v1"],
                "Print the JSON Schema of the document that schemas list prints",
            )])
            .effects(Effects::read_only())
            .document(SCHEMAS_SHOW),
        crumbkit_usage::self_usage_leaf!(&["self", "usage"], "mxv", "MXV_USAGE_LOG")
            .examples(&[Example::new(&[], "Report the findings of the last 7 days")]),
        Leaf::new(&["self", "figures", "list"])
            .examples(&[Example::new(
                &[],
                "Print the figures of each command over the last 7 days",
            )])
            .effects(Effects::read_only())
            .document(SELF_FIGURES_LIST),
        Leaf::new(&["self", "runs", "list"])
            .examples(&[Example::new(
                &[],
                "Print each run of the last 7 days, grouped by session",
            )])
            .effects(Effects::read_only())
            .document(SELF_RUNS_LIST),
        Leaf::new(&["self", "runs", "export"])
            .examples(&[Example::new(
                &["--json"],
                "Print every line of the usage log as JSON",
            )])
            .effects(Effects::read_only())
            .stream(SELF_RUNS_EXPORT),
        SkillsCommand::install_leaf(&["skills", "install"]),
        SkillsCommand::check_leaf(&["skills", "check"]),
        SkillsCommand::print_leaf(&["skills", "print"]),
        Leaf::new(&["completion", "install"])
            .examples(&[
                Example::new(&["--shell", "fish"], "Install mxv's completion for fish"),
                Example::new(
                    &["--shell", "zsh", "--force"],
                    "Install it for zsh, replacing a file or a link that install did not write",
                ),
            ])
            .effects(Effects::additive().idempotent())
            .document(COMPLETION_INSTALL),
        Leaf::new(&["completion", "check"])
            .examples(&[Example::new(
                &["--shell", "zsh"],
                "Report zsh's completion file when it is missing or differs",
            )])
            .effects(Effects::read_only())
            .document(COMPLETION_CHECK),
        Leaf::new(&["completion", "print"])
            .examples(&[Example::new(
                &["--shell", "fish"],
                "Print the registration script for fish",
            )])
            .effects(Effects::read_only())
            .document(COMPLETION_PRINT),
    ]);
