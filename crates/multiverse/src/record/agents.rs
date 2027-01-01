//! The text of a workspace's `AGENTS.md` as mxv writes it.

use super::{Checkout, Workspace, WorkspaceKind};
use crate::printable::in_code;

/// The name of the file in a workspace's directory that tells an agent how
/// to work there.
pub const AGENTS_FILE: &str = "AGENTS.md";

/// Returns the text of a workspace's `AGENTS.md`, which tells an agent
/// where it is, which repository, origin and branch each checkout holds,
/// and how to list, resume or finish the workspace with `mxv`. `origins`
/// holds the origin URL of each checkout, in the record's order, without a
/// user name or password.
#[must_use]
pub fn agents_text(workspace: &Workspace, origins: &[String]) -> String {
    text(workspace, origins, branch_clause)
}

/// Returns the words that name the branch of `checkout`, a checkout of
/// `workspace`, and the remote branch that is its base. A branch with the
/// workspace's name is one that mxv started from the base. Any other branch
/// is one that the origin had, or that the person switched to before an
/// archive, so its words name no start.
pub(crate) fn branch_clause(workspace: &Workspace, checkout: &Checkout) -> String {
    if checkout.branch == workspace.name.as_str() {
        started_from(checkout)
    } else {
        format!(
            "on the branch {}. Its base is {}.",
            in_code(&checkout.branch),
            in_code(&checkout.base)
        )
    }
}

/// Returns the words that say that the branch of `checkout` started from its
/// base.
pub(crate) fn started_from(checkout: &Checkout) -> String {
    format!(
        "on the branch {}, which started from {}.",
        in_code(&checkout.branch),
        in_code(&checkout.base)
    )
}

/// Returns the text of [`agents_text`], with the words about each checkout's
/// branch from `branch`.
fn text(
    workspace: &Workspace,
    origins: &[String],
    branch: impl Fn(&Workspace, &Checkout) -> String,
) -> String {
    let name = workspace.name.as_str();
    let several = workspace.checkouts.len() > 1;
    let work = if several {
        "Work inside the checkouts below, and commit and push\n\
         from each of them."
    } else {
        "Work inside the checkout below, and commit and push\n\
         from there."
    };
    let mut text = format!(
        "# Workspace {name}\n\
         \n\
         This directory is the multiverse workspace `{name}`. mxv created it and\n\
         keeps its record. {work}\n\
         \n\
         ## Checkouts\n\
         \n"
    );
    for (index, checkout) in workspace.checkouts.iter().enumerate() {
        let made = match workspace.kind {
            WorkspaceKind::Worktree => {
                format!("a git worktree of {}", in_code(&checkout.source.display()))
            }
            WorkspaceKind::Clone => format!(
                "a clone of the origin of {} with a `.git` of its own",
                in_code(&checkout.source.display())
            ),
        };
        text.push_str(&format!(
            "- {} is {made} {}\n",
            in_code(&format!("{}/", checkout.name)),
            branch(workspace, checkout),
        ));
        text.push_str(&format!(
            "  Its path is {}",
            in_code(&checkout.path.display())
        ));
        match origins.get(index) {
            Some(origin) => text.push_str(&format!(" and its origin is {}.\n", in_code(origin))),
            None => text.push_str(".\n"),
        }
    }
    if several {
        text.push_str(
            "\nmxv merges the workspace's `mxv.toml` with each checkout's own `mxv.toml`.\n\
             Each process, container and port of a checkout's file is named\n\
             `<folder>-<name>`, such as `api-server` for the process `server` of `api/`.\n",
        );
    }
    let finish = finish(name);
    text.push_str(&format!(
        "\n\
         ## Commands\n\
         \n\
         - `mxv show {name}` prints this workspace's record.\n\
         - `mxv list` lists every workspace.\n\
         - `mxv cd {name} && cd \"$(mxv cd {name})\"` returns to this directory.\n\
         - `mxv up` starts the processes that the checkout's `mxv.toml` declares,\n\
         \x20 `mxv status` reports them, and `mxv down` stops them. Run here, they\n\
         \x20 work on this workspace; elsewhere, `-w {name}` names it.\n\
         {finish}\n\
         - Run a build or test suite that you type here with `deadband run --label\n\
         \x20 <label> -- <command>`, which limits how many heavy jobs the machine runs\n\
         \x20 at once. mxv already does this for a process's `build` step.\n\
         \n\
         This file sits above the checkouts, so git does not see it.\n"
    ));
    text
}

/// Returns every text that this release or an earlier one wrote as the
/// `AGENTS.md` of `workspace`, whose checkouts' origin URLs are `origins`.
/// A file that holds any other text is the person's.
pub(crate) fn written_agents_texts(workspace: &Workspace, origins: &[String]) -> Vec<String> {
    let mut texts = vec![agents_text(workspace, origins)];
    texts.extend(earlier_agents_texts(workspace, origins));
    texts
}

/// Returns each other text that a released mxv wrote as the `AGENTS.md` of
/// `workspace`, whose checkouts' origins are `origins`. mxv 0.18.0 and
/// earlier named one start for every branch, and `mxv remove` alone as the way
/// to finish. mxv 0.17.0 and earlier also wrote another `mxv cd` command.
fn earlier_agents_texts(workspace: &Workspace, origins: &[String]) -> Vec<String> {
    let name = workspace.name.as_str();
    let last = text(workspace, origins, |_, checkout| started_from(checkout))
        .replace(&finish(name), &remove_alone(workspace));
    let entered = format!("- `mxv cd {name} && ");
    let first = last.replace(&entered, "- `");
    vec![last, first]
}

/// Returns the item of the list of commands that says how to finish with the
/// workspace `name`.
fn finish(name: &str) -> String {
    format!(
        "- `mxv archive -w {name} --yes` finishes this workspace, merged or not. It\n\
         \x20 stops the app and services, deletes build and browser-test output, and\n\
         \x20 keeps all other work, which `mxv restore {name}` brings back. If it stops\n\
         \x20 partway, run it again. `mxv remove {name}` is only for work to throw away."
    )
}

/// Returns the item that releases up to 0.18.0 wrote in place of
/// [`finish`], which named `mxv remove` alone.
fn remove_alone(workspace: &Workspace) -> String {
    let name = workspace.name.as_str();
    let refuses = match workspace.kind {
        WorkspaceKind::Worktree => {
            "It refuses while a checkout has uncommitted\n  \
             changes, untracked files, ignored files such as `.env`, or commits\n  \
             that no branch holds. `--force` discards the files and keeps unmerged\n  \
             branches; `--delete-unmerged` deletes unmerged commits."
        }
        WorkspaceKind::Clone => {
            "It refuses while a checkout has uncommitted\n  \
             changes, untracked files, ignored files such as `.env`, stashes, or\n  \
             commits that `origin` does not hold. `--force` discards the files and\n  \
             stashes; `--delete-unmerged` deletes unpushed commits."
        }
    };
    format!(
        "- `mxv remove {name}` removes the checkouts, their branches when they are\n\
         \x20 merged, and the record. {refuses}"
    )
}
