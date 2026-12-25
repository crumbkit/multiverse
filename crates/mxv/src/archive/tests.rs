use std::path::PathBuf;

use multiverse::phase::host::TableEntry;

use super::failure::{Finisher, Given, Holder, Occupant, PinHolder, Repair, repair_texts};
use super::outsider::ancestors;
use super::run::finish_question;
use super::{ArchiveFailure, volumes_clause};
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
pub(crate) fn archive_cases(given: Given) -> Vec<ArchiveFailure> {
    let name = || owned("triage");
    let removal = given.for_verb("remove");
    let given = given.for_verb("archive");
    let mut cases = vec![ArchiveFailure::NotFound { name: name() }];
    cases.extend(
        [
            Holder::Older,
            Holder::Rebuilt,
            Holder::Partly("/work/triage/app".into()),
            Holder::Retired(Vec::new()),
            Holder::Retired(vec!["/mirrors/app.git".into()]),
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
            given,
        },
        ArchiveFailure::MirrorMissing {
            folder: owned("app"),
            mirror: owned("/mirrors/app.git"),
            name: name(),
            given,
            repo: Some("/code/app".into()),
        },
        ArchiveFailure::MirrorMissing {
            folder: owned("app"),
            mirror: owned("/mirrors/app.git"),
            name: name(),
            given,
            repo: None,
        },
        ArchiveFailure::Unkeepable {
            name: name(),
            items: Vec::new(),
            manifest: Vec::new(),
            given,
        },
        ArchiveFailure::Unkeepable {
            name: name(),
            items: Vec::new(),
            manifest: vec![owned("app: results/")],
            given,
        },
        ArchiveFailure::InUse {
            name: name(),
            reason: owned("process 42 works in it"),
            given,
        },
        ArchiveFailure::Unusable {
            folder: owned("app"),
            reason: owned("its directory is gone"),
            name: name(),
            repairs: vec![Repair::Hand(owned(
                "put the directory /work/triage/app back",
            ))],
            given,
        },
        ArchiveFailure::Unusable {
            folder: owned("app"),
            reason: owned("an earlier `mxv add` did not finish it"),
            name: name(),
            repairs: vec![Repair::Resume(Box::default())],
            given,
        },
    ]);
    cases.extend(
        [Finisher::Archive, Finisher::Repair, Finisher::Abandon].map(|finisher| {
            ArchiveFailure::Unfinished {
                name: name(),
                finisher,
                lost: Vec::new(),
            }
        }),
    );
    cases.extend([
        ArchiveFailure::PinsGone {
            name: name(),
            lost: Vec::new(),
            given,
        },
        ArchiveFailure::PinsGone {
            name: name(),
            lost: vec!["/mirrors/app.git".into()],
            given,
        },
        ArchiveFailure::WorkspaceRemoved { name: name() },
        ArchiveFailure::RenameUnfinished {
            name: name(),
            other: owned("triage-20261114"),
        },
        ArchiveFailure::ManifestDisposable {
            name: name(),
            paths: vec![owned("app/target"), owned("app/node_modules")],
            given,
        },
        ArchiveFailure::RecordTooLarge {
            name: name(),
            bytes: 2_000_000,
            most: 1_048_576,
            given,
        },
        ArchiveFailure::VolumesInUse {
            name: name(),
            workspace: owned("triage-2"),
            given: removal,
        },
        ArchiveFailure::Changed {
            name: name(),
            given: removal,
        },
        ArchiveFailure::WorkspaceChanged {
            name: name(),
            given,
        },
    ]);
    cases
}

/// Returns a case of each failure of `mxv restore` and `mxv remove
/// --archived`, with one case for each finisher and kind of holder that
/// changes the recovery.
pub(crate) fn restore_cases(given: Given) -> Vec<ArchiveFailure> {
    let name = || owned("triage");
    let given = given.for_verb("restore");
    let mut cases = vec![
        ArchiveFailure::RestoreMirrorMissing {
            name: name(),
            checkouts: Vec::new(),
            given,
        },
        ArchiveFailure::RestoreNotFound { name: name() },
    ];
    cases.extend(
        [Finisher::Archive, Finisher::Repair, Finisher::Abandon].map(|finisher| {
            ArchiveFailure::RestoreUnfinished {
                name: name(),
                finisher,
                lost: Vec::new(),
            }
        }),
    );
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
            given,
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
            given,
        },
        ArchiveFailure::CommitMissing {
            name: name(),
            folder: owned("app"),
            commit: owned("1111111"),
            holder: PinHolder::Repository("/code/app".into()),
            given,
        },
        ArchiveFailure::CommitMissing {
            name: name(),
            folder: owned("app"),
            commit: owned("1111111"),
            holder: PinHolder::Mirror("/mirrors/app.git".into()),
            given,
        },
        ArchiveFailure::RootFileChanged {
            name: name(),
            path: owned("mxv.toml"),
            copy: "/archives/triage/manifest".into(),
            given,
        },
        ArchiveFailure::IgnoredDamaged {
            name: name(),
            paths: vec![owned("app/.env")],
            tar: "/archives/1f/ignored.tar".into(),
            given,
        },
        ArchiveFailure::IgnoredTaken {
            name: name(),
            paths: vec![owned("app/.env")],
            given,
        },
        ArchiveFailure::RepositoryGone {
            name: name(),
            path: "/code/app".into(),
            given,
        },
        ArchiveFailure::OriginRefused {
            name: name(),
            folder: owned("app"),
            refusal: multiverse::RepoUrlError::Query,
            record: "/archives/triage/archive.json".into(),
            given,
        },
    ]);
    cases
}

/// Returns a case of each failure of an archive, a restore and a removal of
/// an archive, without a flag and with every flag that the caller can give,
/// and one for each repair of a checkout.
pub(crate) fn cases() -> Vec<ArchiveFailure> {
    let mut cases = Vec::new();
    for given in [Given::default(), Given::all(false), Given::all(true)] {
        cases.extend(archive_cases(given));
        cases.extend(restore_cases(given));
        cases.extend(
            repair_texts("/w/app")
                .into_iter()
                .map(|text| ArchiveFailure::Unusable {
                    folder: owned("app"),
                    reason: owned("its HEAD names no commit"),
                    name: owned("triage"),
                    repairs: vec![Repair::Hand(text)],
                    given: given.for_verb("archive"),
                }),
        );
    }
    cases
}

/// The code, the exit code, the steps and the fields of each case.
const ARCHIVE_FAILURES: &str = r#"mxv::archive::not_found exits 1
  recovery Run(Call { target: Command { path: ["list"], args: [] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery Run(Call { target: Typed(["remove", "--archived", "triage", "--dry-run"]), slot: None, root: [] })
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery Run(Call { target: Typed(["restore", "triage", "--dry-run"]), slot: None, root: [] })
  alternative After { repair: "check that the workspace holds every commit and file that you need, because the command restores nothing more and deletes the archive that the workspace was restored from, with its pins and its copies of the workspace's files", then: Terminal(Call { target: Typed(["restore", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery After { repair: "put the directory \"/work/triage/app\" back when you still have it; without it, the dry run fails and names the steps that are left", then: Run(Call { target: Typed(["restore", "triage", "--dry-run"]), slot: None, root: [] }) }
  alternative After { repair: "check that the workspace holds every commit and file that you need, because the command restores nothing more and deletes the archive that the workspace was restored from, with its pins and its copies of the workspace's files", then: Terminal(Call { target: Typed(["restore", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::name_taken exits 1
  recovery After { repair: "put \"/mirrors/app.git\" back, because the pins of the archive's commits were there; without them, the command moves the archive aside, and no restore brings it back", then: Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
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
  recovery After { repair: "put the mirror \"/mirrors/app.git\" back as it was", then: Retry }
  alternative After { repair: "when it is gone for good, make another workspace of the same repository, whose name you choose, which makes a mirror with what origin holds", then: Run(Call { target: Command { path: ["new"], args: [Placeholder("name"), Value { id: "repo", value: "/code/app" }, Flag("no_sweep")] }, slot: None, root: [] }) }
  field folder = Text("app")
  field mirror = Text("/mirrors/app.git")
mxv::archive::mirror_missing exits 1
  recovery After { repair: "put the mirror \"/mirrors/app.git\" back as it was", then: Retry }
  alternative After { repair: "when it is gone for good, make another workspace of the same repository, whose name you choose, which makes a mirror with what origin holds", then: Run(Call { target: Command { path: ["new"], args: [Placeholder("name"), Placeholder("repo"), Flag("no_sweep")] }, slot: None, root: [] }) }
  field folder = Text("app")
  field mirror = Text("/mirrors/app.git")
mxv::archive::unkeepable exits 1
  recovery After { repair: "finish, commit, push or move out each item that this error lists, and abort, discard or delete nothing without asking a person", then: Retry }
  alternative After { repair: "check that you need none of what goes, because the command loses each item that this error lists", then: Terminal(Call { target: Typed(["archive", "--workspace", "triage", "--force"]), slot: None, root: [] }) }
  field name = Text("triage")
  field items = List([])
mxv::archive::unkeepable exits 1
  recovery After { repair: "finish, commit, push or move out each item that this error lists, and abort, discard or delete nothing without asking a person", then: Retry }
  alternative After { repair: "check that you need none of what goes, because the command loses each item that this error lists, and deletes each path that this error says only the repository's mxv.toml declares disposable", then: Terminal(Call { target: Typed(["archive", "--workspace", "triage", "--force"]), slot: None, root: [] }) }
  field name = Text("triage")
  field items = List([])
mxv::archive::in_use exits 1
  recovery After { repair: "stop that process or move it out of the workspace", then: Retry }
  field name = Text("triage")
  field reason = Text("process 42 works in it")
mxv::archive::checkout_unusable exits 1
  recovery After { repair: "put the directory /work/triage/app back", then: Retry }
  field folder = Text("app")
  field reason = Text("its directory is gone")
mxv::archive::checkout_unusable exits 1
  recovery Run(Call { target: Command { path: ["add"], args: [Value { id: "workspace", value: "triage" }, Placeholder("repo"), Value { id: "folder", value: "app" }] }, slot: None, root: [] })
  alternative After { repair: "check that the first run had `--branch triage`, or a `--pr` of that branch", then: Run(Call { target: Command { path: ["add"], args: [Value { id: "workspace", value: "triage" }, Placeholder("repo"), Value { id: "folder", value: "app" }, Value { id: "branch", value: "triage" }] }, slot: None, root: [] }) }
  field folder = Text("app")
  field reason = Text("an earlier `mxv add` did not finish it")
mxv::archive::unfinished exits 1
  recovery Run(Call { target: Command { path: ["archive"], args: [Value { id: "workspace", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::unfinished exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::unfinished exits 1
  recovery Run(Call { target: Typed(["repair", "triage", "--dry-run"]), slot: None, root: [] })
  alternative After { repair: "check that the workspace holds every commit and file that you need, because the command deletes the archive's record, its pins, which keep commits and uncommitted work, and its copies of ignored files, and leaves the workspace as it stands", then: Terminal(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::pins_gone exits 1
  recovery Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] })
  field name = Text("triage")
mxv::archive::pins_gone exits 1
  recovery After { repair: "put \"/mirrors/app.git\" back, because the pins of the archive's commits were there", then: Retry }
  alternative After { repair: "when it is gone for good, give the archive up, because the command moves it aside and no restore brings it back", then: Run(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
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
  alternative After { repair: "check that you need nothing in the paths that this error lists, stop the workspace's units and leave its directory, because the command deletes these paths and every other disposable directory of the workspace, such as target/ and node_modules/, and skips a workspace in use; the archive still follows it", then: Terminal(Call { target: Typed(["clean", "triage", "--disposable", "--idle", "0s"]), slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing in the paths that this error lists, because the archive deletes them", then: Terminal(Call { target: Typed(["archive", "--workspace", "triage"]), slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing in the paths that this error lists and nothing else that an archive cannot keep, because the archive deletes both", then: Terminal(Call { target: Typed(["archive", "--workspace", "triage", "--force"]), slot: None, root: [] }) }
  field name = Text("triage")
  field paths = List([Text("app/target"), Text("app/node_modules")])
mxv::archive::record_too_large exits 1
  recovery After { repair: "move some of the workspace's extra or ignored files out of it", then: Retry }
  field name = Text("triage")
  field bytes = Text("2000000")
  field most = Text("1048576")
mxv::archive::volumes_in_use exits 1
  recovery Run(Call { target: Typed(["remove", "--archived", "triage", "--dry-run"]), slot: None, root: [] })
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain; the docker volumes stay with the workspace triage-2", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field workspace = Text("triage-2")
mxv::archive::changed exits 1
  recovery After { repair: "look at the archive that has the name now", then: Run(Call { target: Typed(["remove", "--archived", "triage", "--dry-run"]), slot: None, root: [] }) }
  alternative After { repair: "then check that you can do without what goes, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
mxv::archive::changed exits 1
  recovery After { repair: "look at the workspace as it now stands", then: Retry }
  field name = Text("triage")
mxv::restore::mirror_missing exits 1
  recovery After { repair: "put each mirror that this error lists back as it was, with every reference that it held", then: Retry }
  alternative After { repair: "when a mirror is gone for good, check that you can do without what this error says that only the mirror held and without each commit that origin no longer holds, because the workspace comes back without them and mxv then deletes the archive", then: Terminal(Call { target: Typed(["restore", "triage", "--from-origin"]), slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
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
mxv::restore::unfinished exits 1
  recovery Run(Call { target: Typed(["repair", "triage", "--dry-run"]), slot: None, root: [] })
  alternative After { repair: "check that the workspace holds every commit and file that you need, because the command deletes the archive's record, its pins, which keep commits and uncommitted work, and its copies of ignored files, and leaves the workspace as it stands", then: Terminal(Call { target: Command { path: ["repair"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  field name = Text("triage")
mxv::restore::name_taken exits 1
  recovery Run(Call { target: Typed(["remove", "triage", "--dry-run"]), slot: None, root: [] })
  alternative After { repair: "move what you want to keep out of the workspace triage, because the command deletes the workspace with its checkouts, the workspace's service data, the secrets that mxv saved for it in the login Keychain, its workspace manifest, which a person may have written, and work that no refusal lists, which is each edit of a file that git's index marks skip-worktree or assume-unchanged, and each stash entry and ignored file inside a submodule, and keeps the archive", then: Terminal(Call { target: Command { path: ["remove"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field path = Text("/work/triage")
mxv::restore::name_taken exits 1
  recovery After { repair: "put the directory \"/work/triage/app\" back when you still have it; without it, the dry run fails and names the steps that are left", then: Run(Call { target: Typed(["restore", "triage", "--dry-run"]), slot: None, root: [] }) }
  alternative After { repair: "check that the workspace holds every commit and file that you need, because the command restores nothing more and deletes the archive that the workspace was restored from, with its pins and its copies of the workspace's files", then: Terminal(Call { target: Typed(["restore", "triage"]), slot: None, root: [] }) }
  alternative After { repair: "move what you want to keep out of the workspace triage, because the command deletes the workspace with its checkouts, the workspace's service data, the secrets that mxv saved for it in the login Keychain, its workspace manifest, which a person may have written, and work that no refusal lists, which is each edit of a file that git's index marks skip-worktree or assume-unchanged, and each stash entry and ignored file inside a submodule, and keeps the archive", then: Terminal(Call { target: Command { path: ["remove"], args: [Value { id: "name", value: "triage" }] }, slot: None, root: [] }) }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field path = Text("/work/triage")
mxv::restore::name_taken exits 1
  recovery After { repair: "move \"/work/triage\" out of the way", then: Retry }
  field name = Text("triage")
  field path = Text("/work/triage")
mxv::restore::branch_moved exits 1
  recovery After { repair: "give the branch another name with `git -C /code/app branch -m triage <BRANCH>`, which keeps its commits", then: Retry }
  field name = Text("triage")
  field folder = Text("app")
  field branch = Text("triage")
  field pinned = Text("1111111")
  field tip = Text("2222222")
mxv::restore::commit_missing exits 1
  recovery After { repair: "bring the commit back from a repository that still holds it with `git -C /code/app fetch <REPOSITORY> 1111111`", then: Retry }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field folder = Text("app")
  field commit = Text("1111111")
mxv::restore::commit_missing exits 1
  recovery After { repair: "put the mirror \"/mirrors/app.git\" back as it was, with every reference that it held", then: Retry }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field folder = Text("app")
  field commit = Text("1111111")
mxv::restore::root_file_changed exits 1
  recovery After { repair: "put the archive's file \"/archives/triage/manifest\" back as it was", then: Retry }
  alternative After { repair: "check that you need nothing that the archive holds, because the command deletes the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain", then: Terminal(Call { target: Typed(["remove", "--archived", "triage"]), slot: None, root: [] }) }
  field name = Text("triage")
  field path = Text("mxv.toml")
mxv::restore::ignored_damaged exits 1
  recovery After { repair: "put the archive's file \"/archives/1f/ignored.tar\" back as it was", then: Retry }
  alternative After { repair: "when it is gone for good, check that you can do without the files that this error lists, because the workspace comes back without them and mxv then deletes the archive", then: Terminal(Call { target: Typed(["restore", "triage", "--force"]), slot: None, root: [] }) }
  field name = Text("triage")
  field paths = List([Text("app/.env")])
mxv::restore::ignored_taken exits 1
  recovery After { repair: "look at what writes these paths into a new checkout, such as a git hook, and stop it", then: Retry }
  field name = Text("triage")
  field paths = List([Text("app/.env")])
mxv::repository::not_found exits 1
  recovery After { repair: "put the repository \"/code/app\" back, because the archived checkout is a worktree of it", then: Retry }
  field path = Text("/code/app")
mxv::archive::origin_refused exits 1
  recovery After { repair: "change the origin of the clone \"app\" in the archive's record \"/archives/triage/archive.json\" to a URL without the query and fragment", then: Retry }
  alternative After { repair: "choose a name for a new workspace, which has only what origin holds, and leave the archive as it is", then: Run(Call { target: Command { path: ["new"], args: [Placeholder("name"), Placeholder("repo"), Flag("no_sweep")] }, slot: None, root: [] }) }
  field name = Text("triage")
  field folder = Text("app")
"#;

#[test]
fn archive_failures_give_their_code_exit_steps_and_fields() {
    let given = Given::default();
    let cases = archive_cases(given).into_iter().chain(restore_cases(given));
    let text: String = cases.map(|case| rendered(&case)).collect();

    assert_eq!(text, ARCHIVE_FAILURES, "\n{text}");
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| owned(name)).collect()
}

#[test]
fn a_question_that_deletes_volumes_names_them_whether_it_is_one_or_many() {
    assert_eq!(
        volumes_clause(&names(&["phase-3f9a.data"])),
        " It deletes the docker volume \"phase-3f9a.data\" and the data in it."
    );
    assert_eq!(
        volumes_clause(&names(&["phase-3f9a.data", "phase-3f9a.search"])),
        " It deletes the docker volumes \"phase-3f9a.data\" and \"phase-3f9a.search\" and the data in them."
    );
    assert_eq!(
        volumes_clause(&names(&["a", "b", "c"])),
        " It deletes the docker volumes \"a\", \"b\" and \"c\" and the data in them."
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
        "Finish the archive of triage? It deletes the docker volumes \"phase-3f9a.data\" and \"phase-3f9a.search\" and the data in them."
    );
}
