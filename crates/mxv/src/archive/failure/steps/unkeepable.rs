//! The next steps for a checkout that cannot be archived.

use std::path::Path;

use crumbkit::{Call, Recovery};
use multiverse::in_quotes;

use super::super::{Given, Repair};
use super::{after, again, archive};
use crate::failures::add::path_value;
use crate::failures::steps::{Steps, resume_step};

/// Returns the step that makes the mirror of `repo` again.
pub(super) fn new_mirror(repo: Option<&Path>) -> Recovery {
    let call = Call::new(&["new"]).arg("name");
    let call = match repo {
        Some(repo) => path_value(call, "repo", repo),
        None => call.arg("repo"),
    };
    after(
        "when it is gone for good, make another workspace of the same repository, whose name you choose, which makes a mirror with what origin holds",
        call.flag("no_sweep"),
    )
}

/// Returns the steps of an archive of the workspace `name` that holds work
/// which an archive cannot keep, beside `manifest`, the paths that only a
/// repository's `mxv.toml` declares disposable.
pub(super) fn unkeepable(name: &str, manifest: &[String], given: Given) -> Steps {
    let volumes = if given.delete_volumes {
        ", and deletes the docker volumes of the workspace with the data in them"
    } else {
        ""
    };
    let declared = if manifest.is_empty() {
        ""
    } else {
        ", and deletes each path that this error says only the repository's mxv.toml declares disposable"
    };
    again(
        "finish, commit, push or move out each item that this error lists, and abort, discard or delete nothing without asking a person",
        given,
        &archive(name),
    )
    .or(Recovery::after(
        format!(
            "check that you need none of what goes, because the command loses each item that this error lists{declared}{volumes}"
        ),
        Given {
            force: true,
            ..given
        }
        .lossy(&archive(name)),
    ))
}

/// Returns the steps of an archive of the workspace `name` that cannot read
/// the checkout `folder`, which each of `repairs` repairs.
pub(super) fn unusable(name: &str, folder: &str, repairs: &[Repair], given: Given) -> Steps {
    match repairs.first() {
        Some(Repair::Hand(text)) => again(text, given, &archive(name)),
        Some(Repair::Resume(resume)) => resume_step(name, folder, resume).into(),
        None => again(
            format!("repair the checkout {} with git", in_quotes(folder)),
            given,
            &archive(name),
        ),
    }
}
