//! The next steps for a checkout that cannot be archived.

use std::path::Path;

use crumbkit::{Call, Recovery, Then};
use multiverse::in_quotes;

use super::super::{Given, Repair};
use super::{after, again, archive};
use crate::failures::add::path_value;
use crate::failures::clean_words;
use crate::failures::steps::{Steps, resume_step, retry_after};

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

/// Returns the steps of an archive with `--yes` of the workspace `name` that
/// only paths that a repository's own `mxv.toml` declares disposable stop. The
/// error lists them, and no step repeats what a repository chose. The first works whatever uses the workspace. `mxv clean` skips a
/// workspace in which a unit or another process works, the caller's shell
/// included, so its step says so.
pub(super) fn manifest_disposable(name: &str, given: Given) -> Steps {
    let volumes = if given.delete_volumes {
        ", and the docker volumes with the data in them"
    } else {
        ""
    };
    let moved =
        "move the paths that this error lists out of the workspace, to a directory that you keep";
    // With `--delete-volumes` the archive itself is a step below, for a
    // person, so its dry run comes first and no retry.
    Steps::from(if given.loses() {
        after(moved, given.checking().call(&archive(name)))
    } else {
        retry_after(moved)
    })
    .or(Recovery::after(
        "check that you need nothing in the paths that this error lists, stop the workspace's units and leave its directory, because the command deletes these paths and every other disposable directory of the workspace, such as target/ and node_modules/, and skips a workspace in use; the archive still follows it",
        Then::Terminal(Call::typed(clean_words(name))),
    ))
    .or(Recovery::after(
        format!("check that you need nothing in the paths that this error lists, because the archive deletes them{volumes}"),
        given.lossy(&archive(name)),
    ))
    .or(Recovery::after(
        format!(
            "check that you need nothing in the paths that this error lists and nothing else that an archive cannot keep, because the archive deletes both{volumes}"
        ),
        Given {
            force: true,
            ..given
        }
        .lossy(&archive(name)),
    ))
}
