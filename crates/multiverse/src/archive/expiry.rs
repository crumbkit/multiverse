//! What an archive holds that is found nowhere else, which keeps it from
//! expiring.
//!
//! [`held`] goes through every field of an archive's record, so a new field
//! does not compile until someone decides whether it protects the archive.

use crate::archive::{Archive, ArchivedCheckout, Kept};
use crate::backend::{KnowsOrigin, RefHolder};
use crate::error::Error;

/// Something that an archive holds and that mxv knows no other copy of, or
/// that leaves a doubt about it. The enum is exhaustive, so a caller that
/// prints each one must handle a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// A restore stopped and left its mark, which a repair undoes first.
    StoppedRestore,
    /// This many commits that `origin` does not hold: those that the archive
    /// recorded as local, those of `HEAD`, and those that no reference of the
    /// workspace reached.
    Commits(usize),
    /// This many commits of `HEAD` that the mirror lacks, and that the clone's
    /// references named as held by `origin` when the workspace was archived.
    /// The mirror may not have fetched them yet, `origin` may have lost them,
    /// or a push to another URL set those references, so the archive can hold
    /// the last copy.
    PushedCommits(usize),
    /// Uncommitted work.
    UncommittedWork,
    /// This many stash entries.
    Stashes(usize),
    /// This many local branches with a commit that `origin` does not hold.
    Branches(usize),
    /// This many local tags that name what `origin` does not hold.
    Tags(usize),
    /// This many references of a worktree that name what `origin` does not
    /// hold.
    WorktreeReferences(usize),
    /// Extra entries of the workspace's directory, such as notes that lay
    /// beside the checkouts.
    LooseFiles,
    /// A manifest of the workspace itself, which a person may have edited.
    WorkspaceManifest,
    /// This many files that the workspace's host kept.
    HostFiles(usize),
}

/// The counts of what the checkouts of an archive hold.
#[derive(Default)]
struct Counts {
    /// The commits, without those of `pushed`.
    commits: usize,
    /// The commits of [`Held::PushedCommits`].
    pushed: usize,
    /// Whether a checkout had uncommitted work.
    uncommitted: bool,
    /// The stash entries.
    stashes: usize,
    /// The local branches.
    branches: usize,
    /// The local tags.
    tags: usize,
    /// The references of a worktree.
    worktree: usize,
}

/// Returns each thing that `archive` holds and that nothing else is known to
/// hold, or none when `origin` holds every commit of it, as `backend` last
/// fetched `origin`. The ignored files, the docker volumes, the service data
/// and the secrets of the workspace are not in the answer, because an
/// archive's expiry deletes them.
///
/// # Errors
///
/// Returns the failure of a lookup, such as in a mirror that is gone. The
/// archive then stays, because nothing says what `origin` holds.
pub(crate) fn held<B: KnowsOrigin>(backend: &B, archive: &Archive) -> Result<Vec<Held>, Error> {
    let Archive {
        // What the archive is.
        version: _,
        id: _,
        state: _,
        time: _,
        name: _,
        workspace_id: _,
        kind: _,
        path: _,
        // The settings of the workspace, which a new one gets again.
        ports: _,
        pinned: _,
        host: _,
        // It says that docker volumes can exist, which go with the archive.
        containers_ran: _,
        // What `--force` lost is in no archive.
        lost: _,
        // The ignored files go with the archive, and its question names them.
        ignored: _,
        manifest_mode: _,
        checkouts,
        root,
        manifest,
        host_files,
        restoring,
    } = archive;
    let mut counts = Counts::default();
    for checkout in checkouts {
        count(backend, checkout, &mut counts)?;
    }
    let Counts {
        commits,
        pushed,
        uncommitted,
        stashes,
        branches,
        tags,
        worktree,
    } = counts;
    Ok([
        (restoring.is_some(), Held::StoppedRestore),
        (commits > 0, Held::Commits(commits)),
        (pushed > 0, Held::PushedCommits(pushed)),
        (uncommitted, Held::UncommittedWork),
        (stashes > 0, Held::Stashes(stashes)),
        (branches > 0, Held::Branches(branches)),
        (tags > 0, Held::Tags(tags)),
        (worktree > 0, Held::WorktreeReferences(worktree)),
        (!root.is_empty(), Held::LooseFiles),
        (manifest.is_some(), Held::WorkspaceManifest),
        (!host_files.is_empty(), Held::HostFiles(host_files.len())),
    ]
    .into_iter()
    .filter_map(|(holds, held)| holds.then_some(held))
    .collect())
}

/// Adds what `checkout` holds to `counts`.
fn count<B: KnowsOrigin>(
    backend: &B,
    checkout: &ArchivedCheckout,
    counts: &mut Counts,
) -> Result<(), Error> {
    let ArchivedCheckout {
        // Where the checkout was and how a restore makes it again.
        folder: _,
        path: _,
        source: _,
        origin: _,
        branch: _,
        detached: _,
        base: _,
        upstream: _,
        upstream_remote: _,
        // The mirror answers what origin holds, and the pin names `commit`.
        mirror: _,
        pin: _,
        commit,
        local_only,
        kept,
    } = checkout;
    let Kept {
        wip,
        stashes,
        branches,
        tags,
        worktree,
        orphans,
    } = kept;
    let holder = checkout.pin_holder();
    let mut commits = vec![commit.clone()];
    commits.extend(orphans.iter().cloned());
    let unheld = backend.unheld(holder, &commits)?;
    if !unheld.is_empty() || !local_only.is_empty() {
        let all = backend
            .count_unheld(holder, &commits)?
            .max(unheld.len())
            .max(local_only.len());
        // The two counts add up to `all`, so the split changes no decision.
        // The split itself is an estimate: a pushed commit below a detached
        // one counts as local, and so can one side of a merge. The mirror can
        // change between the two counts, so the second one counts at most
        // `all`, and each commit of `local_only` stays local.
        // A push from a worktree updates the references that answer for
        // `origin`, so they lack a pushed commit only once `origin` lost it.
        let pushed = match holder {
            RefHolder::Mirror(_) => backend
                .count_unheld(holder, std::slice::from_ref(commit))?
                .min(all)
                .saturating_sub(local_only.len()),
            RefHolder::Repository(_) => 0,
        };
        counts.commits += all.saturating_sub(pushed);
        counts.pushed += pushed;
    }
    counts.uncommitted |= wip.is_some();
    counts.stashes += stashes.len();
    for (names, count) in [
        (branches, &mut counts.branches),
        (tags, &mut counts.tags),
        (worktree, &mut counts.worktree),
    ] {
        let objects: Vec<String> = names.values().cloned().collect();
        *count += backend.unheld(holder, &objects)?.len();
    }
    Ok(())
}
