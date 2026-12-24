use std::path::PathBuf;

use multiverse::phase::host::TableEntry;

use super::failure::{Finisher, Given, Holder, Occupant, PinHolder, Repair};
use super::{ArchiveFailure, ancestors, finish_question, volumes_clause};
use crate::failures::rendered;

fn entry(pid: u32, parent: u32) -> TableEntry {
    TableEntry::new(pid, parent, pid, Some(PathBuf::from("/tmp")), None)
}

#[test]
fn the_walk_collects_each_ancestor_and_stops_before_the_system_parent() {
    let table = [entry(30, 20), entry(20, 10), entry(10, 1), entry(40, 20)];
    assert_eq!(ancestors(&table, 30), [20, 10].into());
}

#[test]
fn a_sibling_that_shares_the_parent_is_no_ancestor() {
    let table = [entry(30, 20), entry(20, 1), entry(40, 20)];
    assert!(!ancestors(&table, 30).contains(&40));
}

#[test]
fn a_loop_in_the_table_ends_the_walk() {
    let table = [entry(30, 20), entry(20, 30)];
    assert_eq!(ancestors(&table, 30), [20, 30].into());
}

#[test]
fn a_process_that_is_its_own_parent_ends_the_walk() {
    let table = [entry(30, 30)];
    assert!(ancestors(&table, 30).is_empty());
}

/// Returns `text` as an owned string.
fn owned(text: &str) -> String {
    text.to_owned()
}

/// Returns a case of each failure of `mxv archive`, with one case for each
/// holder or finisher that changes the recovery. `MirrorLoss` and `Unkept`
/// have no constructor outside the library, so their lists are empty.
fn archive_cases() -> Vec<ArchiveFailure> {
    let name = || owned("triage");
    let mut cases = vec![ArchiveFailure::NotFound { name: name() }];
    cases.extend(
        [
            Holder::Older,
            Holder::Rebuilt,
            Holder::Partly("/work/triage/app".into()),
            Holder::Retired,
            Holder::Retiring,
        ]
        .map(|holder| ArchiveFailure::NameTaken {
            name: name(),
            holder,
        }),
    );
    cases.extend([
        ArchiveFailure::SourceChanged {
            name: name(),
            folder: owned("app"),
            differences: vec![owned("HEAD moved"), owned("a file changed")],
        },
        ArchiveFailure::MirrorMissing {
            folder: owned("app"),
            mirror: owned("/mirrors/app.git"),
            repo: Some("/code/app".into()),
        },
        ArchiveFailure::MirrorMissing {
            folder: owned("app"),
            mirror: owned("/mirrors/app.git"),
            repo: None,
        },
        ArchiveFailure::Unkeepable {
            name: name(),
            items: Vec::new(),
            given: Given::default(),
        },
        ArchiveFailure::InUse {
            name: name(),
            reason: owned("process 42 works in it"),
        },
        ArchiveFailure::Unusable {
            folder: owned("app"),
            reason: owned("its directory is gone"),
            name: name(),
            repairs: vec![
                Repair::Hand(owned("put the directory /work/triage/app back")),
                Repair::Hand(owned("make the worktree")),
            ],
        },
        ArchiveFailure::Unusable {
            folder: owned("app"),
            reason: owned("an earlier `mxv add` did not finish it"),
            name: name(),
            repairs: vec![Repair::Resume(Box::default())],
        },
    ]);
    cases.extend([Finisher::Archive, Finisher::Repair].map(|finisher| {
        ArchiveFailure::Unfinished {
            name: name(),
            finisher,
        }
    }));
    cases.extend([
        ArchiveFailure::PinsGone { name: name() },
        ArchiveFailure::WorkspaceRemoved { name: name() },
        ArchiveFailure::RenameUnfinished {
            name: name(),
            other: owned("triage-20261114"),
        },
        ArchiveFailure::ManifestDisposable {
            name: name(),
            paths: vec![owned("app/target"), owned("app/node_modules")],
            given: Given::default(),
        },
        ArchiveFailure::RecordTooLarge {
            name: name(),
            bytes: 2_000_000,
            most: 1_048_576,
        },
        ArchiveFailure::VolumesInUse {
            name: name(),
            workspace: owned("triage-2"),
            given: Given::default(),
        },
        ArchiveFailure::Changed { name: name() },
        ArchiveFailure::WorkspaceChanged { name: name() },
    ]);
    cases
}

/// Returns a case of each failure of `mxv restore` and `mxv remove
/// --archived`, with one case for each finisher and kind of holder that
/// changes the recovery.
fn restore_cases() -> Vec<ArchiveFailure> {
    let name = || owned("triage");
    let mut cases = vec![
        ArchiveFailure::RestoreMirrorMissing {
            name: name(),
            checkouts: Vec::new(),
            given: Given::default(),
        },
        ArchiveFailure::RestoreNotFound { name: name() },
    ];
    cases.extend([Finisher::Archive, Finisher::Repair].map(|finisher| {
        ArchiveFailure::RestoreUnfinished {
            name: name(),
            finisher,
        }
    }));
    cases.extend(
        [
            Occupant::Workspace,
            Occupant::Partly("/work/triage/app".into()),
            Occupant::Directory,
        ]
        .map(|occupant| ArchiveFailure::RestoreNameTaken {
            name: name(),
            path: owned("/work/triage"),
            occupant,
        }),
    );
    cases.extend([
        ArchiveFailure::BranchMoved {
            name: name(),
            folder: owned("app"),
            branch: owned("triage"),
            pinned: owned("1111111"),
            tip: owned("2222222"),
            repository: "/code/app".into(),
        },
        ArchiveFailure::CommitMissing {
            name: name(),
            folder: owned("app"),
            commit: owned("1111111"),
            holder: PinHolder::Repository("/code/app".into()),
        },
        ArchiveFailure::CommitMissing {
            name: name(),
            folder: owned("app"),
            commit: owned("1111111"),
            holder: PinHolder::Mirror("/mirrors/app.git".into()),
        },
        ArchiveFailure::RootFileChanged {
            name: name(),
            path: owned("mxv.toml"),
            copy: "/archives/triage/manifest".into(),
        },
        ArchiveFailure::IgnoredDamaged {
            name: name(),
            paths: vec![owned("app/.env")],
            given: Given::default(),
        },
        ArchiveFailure::IgnoredTaken {
            name: name(),
            paths: vec![owned("app/.env")],
        },
    ]);
    cases
}

/// Returns a case of each failure of an archive, a restore and a removal of
/// an archive, for the checks of every step.
pub(crate) fn cases() -> Vec<ArchiveFailure> {
    archive_cases().into_iter().chain(restore_cases()).collect()
}

/// The code, the exit code, the steps and the fields of each case.
const ARCHIVE_FAILURES: &str = r#"mxv::archive::not_found exits 1
  recovery Run(Call { target: Command { path: ["list"], args: [] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery Run(Call { target: Command { path: ["restore"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery After { repair: "put the directory /work/triage/app back when you still have it; without it, the command changes nothing and names what to remove first", then: Run(Call { target: Command { path: ["restore"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::source_changed exits 1
  recovery After { repair: "look at what changed", then: Retry }
  field name = Text("triage")
  field folder = Text("app")
  field differences = List([Text("HEAD moved"), Text("a file changed")])
mxv::archive::mirror_missing exits 1
  recovery After { repair: "choose a name for another workspace of the same repository, because making one makes the mirror too, and you can remove it once this workspace is archived", then: Run(Call { target: Command { path: ["new"], args: [Placeholder("name"), Value { id: "repo", value: "/code/app" }] }, slot: None, root: [] }) }
  alternative After { repair: "put the mirror /mirrors/app.git back", then: Retry }
  field folder = Text("app")
  field mirror = Text("/mirrors/app.git")
mxv::archive::mirror_missing exits 1
  recovery After { repair: "choose a name for another workspace of the same repository, because making one makes the mirror too, and you can remove it once this workspace is archived", then: Run(Call { target: Command { path: ["new"], args: [Placeholder("name"), Placeholder("repo")] }, slot: None, root: [] }) }
  alternative After { repair: "put the mirror /mirrors/app.git back", then: Retry }
  field folder = Text("app")
  field mirror = Text("/mirrors/app.git")
mxv::archive::unkeepable exits 1
  recovery After { repair: "do what this error says for each item", then: Retry }
  alternative After { repair: "check that you need none of the items that this error lists, because the archive loses them", then: Run(Call { target: Typed(["archive", "--workspace", "triage", "--force"]), slot: None, root: [] }) }
  field name = Text("triage")
  field items = List([])
mxv::archive::in_use exits 1
  recovery After { repair: "stop that process or move it out of the workspace", then: Retry }
  field name = Text("triage")
  field reason = Text("process 42 works in it")
mxv::archive::checkout_unusable exits 1
  recovery After { repair: "put the directory /work/triage/app back", then: Retry }
  alternative After { repair: "make the worktree", then: Retry }
  field folder = Text("app")
  field reason = Text("its directory is gone")
mxv::archive::checkout_unusable exits 1
  recovery Run(Call { target: Command { path: ["add"], args: [Value { id: "workspace", value: "triage" }, Placeholder("repo"), Value { id: "folder", value: "app" }] }, slot: None, root: [] })
  field folder = Text("app")
  field reason = Text("an earlier `mxv add` did not finish it")
mxv::archive::unfinished exits 1
  recovery Run(Call { target: Command { path: ["archive"], args: [Value { id: "workspace", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::unfinished exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::pins_gone exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::workspace_removed exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::rename_unfinished exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
  field other = Text("triage-20261114")
mxv::archive::manifest_disposable exits 1
  recovery After { repair: "move the paths that this error lists out of the workspace, to a directory that you keep", then: Retry }
  alternative After { repair: "check that the paths that this error lists hold nothing you want to keep, stop the workspace's units and leave its directory, because the command deletes the paths and skips a workspace in use", then: Run(Call { target: Typed(["clean", "triage", "--disposable", "--idle", "0s", "--yes"]), slot: None, root: [] }) }
  alternative Terminal(Call { target: Typed(["archive", "--workspace", "triage"]), slot: None, root: [] })
  alternative After { repair: "check that you need neither the paths that this error lists nor anything else that an archive cannot keep, because the archive loses them", then: Run(Call { target: Typed(["archive", "--workspace", "triage", "--force", "--yes"]), slot: None, root: [] }) }
  field name = Text("triage")
  field paths = List([Text("app/target"), Text("app/node_modules")])
mxv::archive::record_too_large exits 1
  recovery After { repair: "move or delete some of the workspace's extra or ignored files", then: Retry }
  field name = Text("triage")
  field bytes = Text("2000000")
  field most = Text("1048576")
mxv::archive::volumes_in_use exits 1
  recovery After { repair: "check that you need nothing that the archive holds, because the command deletes it; the docker volumes stay with the workspace triage-2", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field workspace = Text("triage-2")
mxv::archive::changed exits 1
  recovery After { repair: "look at the archive that has the name now, because the command deletes it", then: Retry }
  field name = Text("triage")
mxv::archive::changed exits 1
  recovery After { repair: "look at the workspace as it now stands", then: Retry }
  field name = Text("triage")
mxv::restore::mirror_missing exits 1
  recovery Run(Call { target: Typed(["restore", "triage", "--from-origin"]), slot: None, root: [] })
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field mirrors = List([])
  field lost = List([])
mxv::restore::not_found exits 1
  recovery Run(Call { target: Command { path: ["list"], args: [] }, slot: None, root: [] })
  field name = Text("triage")
mxv::restore::unfinished exits 1
  recovery Run(Call { target: Command { path: ["archive"], args: [Value { id: "workspace", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::restore::unfinished exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::restore::name_taken exits 1
  recovery After { repair: "move what you want to keep out of the workspace triage, because the command deletes the workspace and keeps the archive", then: Terminal(Call { target: Command { path: ["remove"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field path = Text("/work/triage")
mxv::restore::name_taken exits 1
  recovery After { repair: "put the directory /work/triage/app back", then: Retry }
  alternative After { repair: "move what you want to keep out of the workspace triage, because the command deletes the workspace and keeps the archive", then: Terminal(Call { target: Command { path: ["remove"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field path = Text("/work/triage")
mxv::restore::name_taken exits 1
  recovery After { repair: "move /work/triage out of the way", then: Retry }
  field name = Text("triage")
  field path = Text("/work/triage")
mxv::restore::branch_moved exits 1
  recovery After { repair: "give the branch another name with `git -C /code/app branch -m triage <BRANCH>`", then: Retry }
  alternative After { repair: "check that you need no commit that only the branch holds, and point it back with `git -C /code/app branch --force triage 1111111`", then: Retry }
  field name = Text("triage")
  field folder = Text("app")
  field branch = Text("triage")
  field pinned = Text("1111111")
  field tip = Text("2222222")
mxv::restore::commit_missing exits 1
  recovery After { repair: "bring the commit back from a repository that still holds it with `git -C /code/app fetch <REPOSITORY> 1111111`", then: Retry }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field folder = Text("app")
  field commit = Text("1111111")
mxv::restore::commit_missing exits 1
  recovery After { repair: "put the mirror /mirrors/app.git back with every reference that it held", then: Retry }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field folder = Text("app")
  field commit = Text("1111111")
mxv::restore::root_file_changed exits 1
  recovery After { repair: "put the archive's file /archives/triage/manifest back as it was", then: Retry }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field path = Text("mxv.toml")
mxv::restore::ignored_damaged exits 1
  recovery After { repair: "check that you can do without the files that this error lists, because the workspace comes back without them and mxv then deletes the archive", then: Run(Call { target: Typed(["restore", "triage", "--force"]), slot: None, root: [] }) }
  field name = Text("triage")
  field paths = List([Text("app/.env")])
mxv::restore::ignored_taken exits 1
  recovery After { repair: "look at what writes these paths into a new checkout, such as a git hook, and stop it", then: Retry }
  field name = Text("triage")
  field paths = List([Text("app/.env")])
"#;

#[test]
fn archive_failures_give_their_code_exit_steps_and_fields() {
    let text: String = cases().iter().map(|case| rendered(case)).collect();

    assert_eq!(text, ARCHIVE_FAILURES, "\n{text}");
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| owned(name)).collect()
}

#[test]
fn a_question_that_deletes_volumes_names_them_whether_it_is_one_or_many() {
    assert_eq!(
        volumes_clause(&names(&["phase-3f9a.data"])),
        " It deletes the docker volume phase-3f9a.data and the data in it."
    );
    assert_eq!(
        volumes_clause(&names(&["phase-3f9a.data", "phase-3f9a.search"])),
        " It deletes the docker volumes phase-3f9a.data and phase-3f9a.search and the data in them."
    );
    assert_eq!(
        volumes_clause(&names(&["a", "b", "c"])),
        " It deletes the docker volumes a, b and c and the data in them."
    );
}

#[test]
fn a_question_that_deletes_no_volume_adds_nothing() {
    assert_eq!(volumes_clause(&[]), "");
}

#[test]
fn the_question_of_a_finish_that_deletes_volumes_ends_with_the_volumes_it_names() {
    let name = "triage".parse().unwrap();

    assert_eq!(
        finish_question(&name, &names(&["phase-3f9a.data", "phase-3f9a.search"])),
        "Finish the archive of triage? It deletes the docker volumes phase-3f9a.data and phase-3f9a.search and the data in them."
    );
}
