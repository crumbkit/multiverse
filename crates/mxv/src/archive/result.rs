//! What an archive kept, deleted and left out, as `mxv archive` prints it.

use multiverse::{
    Archive, ArchivePlan, ArchivedCheckout, DisposablePath, IgnoredKind, Uncommitted,
};
use schemars::JsonSchema;
use serde::Serialize;

use super::options::WithYes;
use crate::calls;
use crate::rows::LifecycleState;

/// Where one checkout's commit is kept.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PinRow {
    /// The checkout's folder.
    pub(super) folder: String,
    /// The branch of the checkout, or null for a detached `HEAD`.
    pub(super) branch: Option<String>,
    /// The commit that the checkout's `HEAD` named.
    pub(super) commit: String,
    /// The repository or mirror that holds the reference.
    pub(super) repository: String,
    /// The reference that keeps the commit.
    pub(super) reference: String,
}

/// What an archive kept of one checkout besides the commit of its `HEAD`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct KeptRow {
    /// The checkout's folder.
    pub(super) folder: String,
    /// The branch of the checkout, or null for a detached `HEAD`.
    pub(super) branch: Option<String>,
    /// Whether the archive kept uncommitted work, which restore puts back
    /// uncommitted.
    pub(super) uncommitted: bool,
    /// Each staged or unstaged change of a tracked file, as
    /// `git status --porcelain` prints it, such as ` M src/lib.rs`.
    pub(super) changes: Vec<String>,
    /// Each untracked path, relative to the checkout. A directory ends
    /// with `/`.
    pub(super) untracked: Vec<String>,
    /// The number of stash entries.
    pub(super) stashes: usize,
    /// Each local branch besides the checkout's own.
    pub(super) branches: Vec<String>,
    /// Each tag that origin does not hold.
    pub(super) tags: Vec<String>,
    /// Each per-worktree reference, by its name below `refs/worktree/`.
    pub(super) worktree: Vec<String>,
    /// Each commit that no branch reaches, which restore keeps under
    /// `refs/mxv/kept/`.
    pub(super) orphans: Vec<String>,
}

impl KeptRow {
    /// Returns what the archive keeps of `checkout`, whose uncommitted
    /// work `uncommitted` lists, or `None` when it keeps nothing besides
    /// `HEAD`.
    fn of(checkout: &ArchivedCheckout, uncommitted: &[Uncommitted]) -> Option<Self> {
        let lines: Vec<&String> = uncommitted
            .iter()
            .filter(|work| work.folder == checkout.folder)
            .flat_map(|work| &work.changes)
            .collect();
        let kept = &checkout.kept;
        let row = Self {
            folder: checkout.folder.clone(),
            branch: (!checkout.detached).then(|| checkout.branch.clone()),
            uncommitted: kept.wip.is_some() || !lines.is_empty(),
            changes: lines
                .iter()
                .filter(|line| !line.starts_with("??"))
                .map(|line| (*line).clone())
                .collect(),
            untracked: lines
                .iter()
                .filter_map(|line| line.strip_prefix("?? "))
                .map(str::to_owned)
                .collect(),
            stashes: kept.stashes.len(),
            branches: kept.branches.keys().cloned().collect(),
            tags: kept.tags.keys().cloned().collect(),
            worktree: kept.worktree.keys().cloned().collect(),
            orphans: kept.orphans.clone(),
        };
        let empty = !row.uncommitted
            && row.stashes == 0
            && row.branches.is_empty()
            && row.tags.is_empty()
            && row.worktree.is_empty()
            && row.orphans.is_empty();
        (!empty).then_some(row)
    }
}

/// The ignored files and links of one checkout that an archive keeps in
/// its private tar.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct IgnoredRow {
    /// The checkout's folder.
    pub(super) folder: String,
    /// Each file or link, relative to the workspace's directory, such as
    /// `app/.env`.
    pub(super) paths: Vec<String>,
    /// The bytes of the files, which leaves out the links.
    pub(super) bytes: u64,
}

impl IgnoredRow {
    /// Returns one row for each folder of `entries`, each a folder, a path
    /// relative to the workspace's directory and a number of bytes, in the
    /// order that the folders first appear.
    fn grouped(entries: impl IntoIterator<Item = (String, String, u64)>) -> Vec<Self> {
        let mut rows: Vec<Self> = Vec::new();
        for (folder, path, bytes) in entries {
            match rows.iter_mut().find(|row| row.folder == folder) {
                Some(row) => {
                    row.paths.push(path);
                    row.bytes += bytes;
                }
                None => rows.push(Self {
                    folder,
                    paths: vec![path],
                    bytes,
                }),
            }
        }
        rows
    }

    /// Returns the rows of what `plan` would keep.
    pub(super) fn planned(plan: &ArchivePlan) -> Vec<Self> {
        Self::grouped(
            plan.ignored
                .iter()
                .map(|source| (source.folder.clone(), source.archived(), source.bytes)),
        )
    }

    /// Returns the rows of what `archive` keeps.
    fn kept(archive: &Archive) -> Vec<Self> {
        Self::grouped(archive.ignored.iter().map(|entry| {
            let bytes = if matches!(entry.kind, IgnoredKind::File) {
                entry.size
            } else {
                0
            };
            (entry.folder().to_owned(), entry.path.clone(), bytes)
        }))
    }
}

/// One disposable directory that an archive deletes, because a build makes
/// it again.
#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct DisposableRow {
    /// The checkout's folder.
    pub(super) folder: String,
    /// The directory, relative to the checkout, with `/` after it, such as
    /// `target/`.
    pub(super) path: String,
    /// The bytes that the directory took on disk.
    pub(super) bytes: u64,
}

impl DisposableRow {
    /// Returns the directory relative to the workspace's directory, such as
    /// `app/target/`.
    pub(super) fn named(&self) -> String {
        format!("{}/{}", self.folder, self.path)
    }

    /// Returns the rows of `paths`.
    pub(super) fn of(paths: &[DisposablePath]) -> Vec<Self> {
        paths
            .iter()
            .map(|found| Self {
                folder: found.checkout.clone(),
                path: found.path.clone(),
                bytes: found.bytes,
            })
            .collect()
    }
}

/// What `mxv archive` did, or would do on a dry run.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ArchiveResult {
    /// Whether the run archived the workspace, would archive it on a dry
    /// run, or had nothing to do because no workspace has the name and its
    /// archive has finished. An unchanged result lists the archive's pins.
    pub(super) state: LifecycleState,
    /// The workspace's name.
    pub(super) name: String,
    /// The workspace's directory.
    pub(super) path: String,
    /// Where each checkout's commit is kept.
    pub(super) pins: Vec<PinRow>,
    /// Each commit that exists only on this machine, with the checkout's
    /// folder in front. The archive pushes nothing.
    pub(super) local_only: Vec<String>,
    /// What the archive kept of each checkout besides its commit, or would
    /// keep, for each checkout that keeps something.
    pub(super) kept: Vec<KeptRow>,
    /// The ignored files and links that the archive kept in a private tar,
    /// or would keep, for each checkout that has some. Restore writes them
    /// back.
    pub(super) ignored: Vec<IgnoredRow>,
    /// What `--force` lost, or would lose.
    pub(super) lost: Vec<String>,
    /// The workspace's units that the run stopped, or would stop.
    pub(super) stopped: Vec<String>,
    /// The disposable directories that the run deleted, or would delete,
    /// because a build makes them again.
    pub(super) disposable: Vec<DisposableRow>,
    /// Each entry that a process wrote at the top level of a disposable
    /// directory after mxv measured it, with the checkout's folder in
    /// front, such as `app: target/late.o`. The run deleted it with the
    /// directory.
    pub(super) late: Vec<String>,
    /// The extra entries of the workspace's directory that the archive
    /// holds.
    pub(super) root_files: Vec<String>,
    /// The docker volumes that `--delete-volumes` deleted.
    pub(super) volumes: Vec<String>,
    /// What the run could not read or finish, one sentence for each.
    pub(super) warnings: Vec<String>,
    /// The command that brings the workspace back.
    pub(super) restore: String,
    /// The directory to change to, when the current directory was inside
    /// the workspace, or null.
    pub(super) cd: Option<String>,
    /// What an archive with `--yes` would do otherwise, on a dry run without
    /// it, or null when nothing differs.
    pub(super) with_yes: Option<WithYes>,
    /// Whether the result reports a dry run, which changed nothing.
    #[serde(skip)]
    pub(super) planned: bool,
    /// Whether the archive holds the mark of a restore that stopped, so the
    /// next restore first deletes what that one made.
    #[serde(skip)]
    pub(super) marked: bool,
}

impl ArchiveResult {
    /// Returns whether an earlier run had already archived the workspace,
    /// so this run changed nothing.
    pub(crate) fn already_archived(&self) -> bool {
        self.state == LifecycleState::Unchanged
    }

    /// Returns the folder of each checkout whose uncommitted work the
    /// archive kept as work-in-progress commits, which restore puts back
    /// uncommitted.
    pub(crate) fn uncommitted_folders(&self) -> Vec<String> {
        self.kept
            .iter()
            .filter(|row| row.uncommitted)
            .map(|row| row.folder.clone())
            .collect()
    }

    /// Returns what the run could not read or finish, one sentence for
    /// each.
    pub(crate) fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// What an archive did beyond the record, for its result.
#[derive(Default)]
pub(super) struct Done {
    /// The units that the run stopped.
    pub(super) stopped: Vec<String>,
    /// The disposable directories that the run deleted.
    pub(super) disposable: Vec<DisposableRow>,
    /// The entries written into a disposable directory after mxv measured
    /// it, which the run deleted.
    pub(super) late: Vec<String>,
    /// The volumes that the run deleted.
    pub(super) volumes: Vec<String>,
    /// The warnings.
    pub(super) warnings: Vec<String>,
    /// The directory to change to.
    pub(super) cd: Option<String>,
}

/// Returns what the archive keeps of each of `checkouts`, whose
/// uncommitted work `uncommitted` lists.
fn kept_rows(checkouts: &[ArchivedCheckout], uncommitted: &[Uncommitted]) -> Vec<KeptRow> {
    checkouts
        .iter()
        .filter_map(|checkout| KeptRow::of(checkout, uncommitted))
        .collect()
}

/// Returns the result of the archive of the checkouts of `archive`, whose
/// uncommitted work `uncommitted` lists.
pub(super) fn result_of(
    archive: &Archive,
    uncommitted: &[Uncommitted],
    done: Done,
    planned: bool,
) -> ArchiveResult {
    ArchiveResult {
        state: LifecycleState::of(planned),
        name: archive.name.to_string(),
        path: archive.path.display().to_string(),
        pins: pin_rows(&archive.checkouts),
        local_only: local_only(&archive.checkouts),
        kept: kept_rows(&archive.checkouts, uncommitted),
        ignored: IgnoredRow::kept(archive),
        lost: archive.lost.clone(),
        stopped: done.stopped,
        disposable: done.disposable,
        late: done.late,
        root_files: archive
            .root
            .iter()
            .map(|entry| entry.path.clone())
            .collect(),
        volumes: done.volumes,
        warnings: done.warnings,
        restore: calls::line(&calls::restore(archive.name.as_str())),
        cd: done.cd,
        with_yes: None,
        planned,
        marked: archive.restoring.is_some(),
    }
}

/// Returns the result of an archive of a name whose archive `archive` has
/// finished, which has nothing to do. `planned` is set on a dry run, as
/// for every result.
pub(super) fn unchanged(archive: &Archive, planned: bool) -> ArchiveResult {
    ArchiveResult {
        state: LifecycleState::Unchanged,
        ..result_of(archive, &[], Done::default(), planned)
    }
}

/// Returns where each checkout's commit is kept.
fn pin_rows(checkouts: &[ArchivedCheckout]) -> Vec<PinRow> {
    checkouts
        .iter()
        .map(|checkout| PinRow {
            folder: checkout.folder.clone(),
            branch: (!checkout.detached).then(|| checkout.branch.clone()),
            commit: checkout.commit.clone(),
            repository: checkout.pin_repository().display().to_string(),
            reference: checkout.pin.clone(),
        })
        .collect()
}

/// Returns each commit that exists only on this machine, with the
/// checkout's folder in front.
fn local_only(checkouts: &[ArchivedCheckout]) -> Vec<String> {
    checkouts
        .iter()
        .flat_map(|checkout| {
            checkout
                .local_only
                .iter()
                .map(|commit| format!("{}: {commit}", checkout.folder))
        })
        .collect()
}

/// Returns the result of a dry run of `plan`.
pub(super) fn dry_result(
    plan: &ArchivePlan,
    running: Vec<String>,
    cd: Option<String>,
) -> ArchiveResult {
    let workspace = &plan.removal.workspace;
    ArchiveResult {
        state: LifecycleState::Planned,
        name: workspace.name.to_string(),
        path: workspace.path.display().to_string(),
        pins: pin_rows(&plan.checkouts),
        local_only: local_only(&plan.checkouts),
        kept: kept_rows(&plan.checkouts, &plan.uncommitted),
        ignored: IgnoredRow::planned(plan),
        lost: plan.lost.clone(),
        stopped: running,
        disposable: DisposableRow::of(&plan.disposable),
        late: Vec::new(),
        root_files: plan.root.clone(),
        volumes: Vec::new(),
        warnings: plan.warnings.clone(),
        restore: calls::line(&calls::restore(workspace.name.as_str())),
        cd,
        with_yes: None,
        planned: true,
        marked: false,
    }
}
