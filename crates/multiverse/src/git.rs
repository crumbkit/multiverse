//! The git backend. [`Git`] implements [`Backend`] with one short method for
//! each operation, and the modules below run the commands. [`run`](mod@run)
//! describes how a command runs, and starts each one but the pipe of
//! [`detached`].

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::address::Address;
use crate::backend::{
    Backend, Changes, Concealed, FindsRewritten, Head, KnowsOrigin, LargeFile, Listed,
    ListsCheckouts, LocalNames, OriginHeads, RefHolder, Repository, Rewritten, StashEntry,
    WipCommits, WipTrees,
};
use crate::error::Error;
use crate::host::Host;
use crate::repo_url::GitRemote;

mod archive;
mod branches;
mod checkouts;
mod concealed;
mod contact;
mod detached;
mod heads;
mod ignored;
mod mirror_file;
mod mirror_record;
mod mirrors;
mod modules;
mod origin_copies;
mod run;
mod settings;
mod shared_names;
mod ssh;
mod stderr;
#[cfg(test)]
mod tests;
mod unheld;
mod unpushed;

pub(crate) use ignored::{ignores_folders, tracks_in_any_case};
pub(crate) use mirror_record::chosen_address;
use modules::module_dirs;
use run::{
    Finished, lines, run, run_fed, run_in_holder, run_in_mirror, run_keeping, run_ok, run_sealed,
    run_unswayed, run_with, run_with_input, trimmed,
};
#[cfg(test)]
pub(crate) use ssh::{env_of_this_thread, take_env, with_env, without_config_of_the_person};
pub(crate) use stderr::explanation;
use stderr::signal;
use unpushed::origin_refs;

/// The deadline of `git fetch`, which talks to the network.
pub const FETCH_DEADLINE: Duration = Duration::from_secs(120);

/// The deadline of `git worktree add`, which writes every file of the
/// checkout and runs the repository's `post-checkout` hook, and may fetch
/// large files through a filter such as Git LFS.
pub const CHECKOUT_DEADLINE: Duration = Duration::from_secs(600);

/// The deadline of every other git command, which reads or writes only local files.
pub const LOCAL_DEADLINE: Duration = Duration::from_secs(30);

/// The most bytes of each output stream that a command keeps.
pub const MOST_OUTPUT_BYTES: u64 = 1024 * 1024;

/// The most bytes of output that a listing of every path of a checkout, or
/// of every branch of an origin, keeps, because a listing that stops early
/// would hide work or a branch.
const MOST_LISTING_BYTES: u64 = 256 * 1024 * 1024;

/// The program that this backend runs.
const GIT: &str = "git";

/// The key of a mirror's config that holds the URL the person chose for it,
/// with the user name of an SSH URL and without a password.
const MIRROR_ORIGIN_KEY: &str = "mxv.origin";

/// The git backend, which runs the `git` program found on `PATH`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Git;

impl ListsCheckouts for Git {
    fn listed_checkout(&self, repository: &Path, checkout: &Path) -> Result<Option<Listed>, Error> {
        checkouts::listed_checkout(repository, checkout)
    }

    fn checkouts_on(&self, repository: &Path, branch: &str) -> Result<Vec<PathBuf>, Error> {
        checkouts::checkouts_on(repository, branch)
    }

    fn superproject(&self, repository: &Path) -> Result<Option<PathBuf>, Error> {
        checkouts::superproject(repository)
    }
}

impl FindsRewritten for Git {
    fn rewritten(&self, dir: &Path, skip: &[String], scratch: &Path) -> Result<Rewritten, Error> {
        concealed::rewritten(dir, skip, scratch)
    }

    fn worktree_names(&self, dir: &Path) -> Result<LocalNames, Error> {
        concealed::worktree_names(dir)
    }
}

impl KnowsOrigin for Git {
    fn unheld(&self, holder: RefHolder<'_>, objects: &[String]) -> Result<Vec<String>, Error> {
        unheld::unheld(holder, objects)
    }

    fn count_unheld(&self, holder: RefHolder<'_>, commits: &[String]) -> Result<usize, Error> {
        unheld::count_unheld(holder, commits)
    }
}

impl Backend for Git {
    fn repository(&self, path: &Path) -> Result<Repository, Error> {
        checkouts::repository(path)
    }

    fn fetch(&self, repository: &Path) -> Result<(), Error> {
        branches::fetch(repository)
    }

    fn base(&self, repository: &Path) -> Result<String, Error> {
        branches::base(repository)
    }

    fn branch_tip(&self, repository: &Path, branch: &str) -> Result<Option<String>, Error> {
        branches::branch_tip(repository, branch)
    }

    fn create_branch(
        &self,
        repository: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Option<String>, Error> {
        branches::create_branch(repository, branch, base)
    }

    fn add_checkout(
        &self,
        repository: &Path,
        checkout: &Path,
        branch: &str,
    ) -> Result<String, Error> {
        checkouts::add_checkout(repository, checkout, branch)
    }

    fn unlock_checkout(&self, repository: &Path, checkout: &Path) -> Result<(), Error> {
        checkouts::unlock_checkout(repository, checkout)
    }

    fn head(&self, checkout: &Path) -> Result<Head, Error> {
        checkouts::head(checkout)
    }

    fn changes(&self, checkout: &Path) -> Result<Changes, Error> {
        checkouts::changes(checkout)
    }

    fn tracks(&self, checkout: &Path, path: &str) -> Result<bool, Error> {
        checkouts::tracks(checkout, path)
    }

    fn ignores(&self, checkout: &Path, paths: &[PathBuf]) -> Result<bool, Error> {
        checkouts::ignores(checkout, paths)
    }

    fn remove_checkout(
        &self,
        repository: &Path,
        checkout: &Path,
        force: bool,
    ) -> Result<(), Error> {
        checkouts::remove_checkout(repository, checkout, force)
    }

    fn prune_checkouts(&self, repository: &Path) -> Result<(), Error> {
        checkouts::prune_checkouts(repository)
    }

    fn unmerged_commits(
        &self,
        repository: &Path,
        revision: &str,
        base: &str,
    ) -> Result<Option<u32>, Error> {
        branches::unmerged_commits(repository, revision, base)
    }

    fn stray_commits(&self, dir: &Path, revision: &str) -> Result<u32, Error> {
        branches::stray_commits(dir, revision)
    }

    fn origin_url(&self, repository: &Path) -> Result<GitRemote, Error> {
        mirrors::origin_url(repository)
    }

    fn prepare_mirror(&self, mirror: &Path) -> Result<(), Error> {
        mirrors::prepare_mirror(mirror)
    }

    fn fetch_mirror(&self, mirror: &Path, from: &Address, default: &str) -> Result<(), Error> {
        mirrors::fetch_mirror(mirror, from, default)
    }

    fn mirror_origin(&self, mirror: &Path) -> Result<Option<String>, Error> {
        mirror_record::recorded(mirror)
    }

    fn origin_heads(
        &self,
        mirror: &Path,
        url: &GitRemote,
        pull_request: Option<NonZeroU64>,
    ) -> Result<OriginHeads, Error> {
        heads::origin_heads(mirror, url, pull_request)
    }

    fn mirror_default(&self, mirror: &Path) -> Result<Option<String>, Error> {
        mirrors::mirror_default(mirror)
    }

    fn clone_mirror(&self, mirror: &Path, checkout: &Path, url: &GitRemote) -> Result<(), Error> {
        mirrors::clone_mirror(mirror, checkout, url)
    }

    fn exclude_file(&self, repository: &Path) -> Result<PathBuf, Error> {
        checkouts::exclude_file(repository)
    }

    fn switch_branch(&self, checkout: &Path, branch: &str) -> Result<String, Error> {
        checkouts::switch_branch(checkout, branch)
    }

    fn unpushed_commits(&self, checkout: &Path, host: &Host) -> Result<Vec<String>, Error> {
        unpushed::unpushed_commits(checkout, host)
    }

    fn stashes(&self, checkout: &Path) -> Result<Vec<String>, Error> {
        unpushed::stashes(checkout)
    }

    fn delete_branch_at(&self, repository: &Path, branch: &str, commit: &str) -> Result<(), Error> {
        branches::delete_branch_at(repository, branch, commit)
    }

    fn write_ref(&self, repository: &Path, reference: &str, commit: &str) -> Result<(), Error> {
        archive::write_ref(repository, reference, commit)
    }

    fn fetch_into_mirror(
        &self,
        mirror: &Path,
        checkout: &Path,
        refs: &[(String, String)],
    ) -> Result<(), Error> {
        archive::fetch_into_mirror(mirror, checkout, refs)
    }

    fn refs_under(
        &self,
        holder: RefHolder<'_>,
        prefix: &str,
    ) -> Result<Vec<(String, String)>, Error> {
        archive::refs_under(holder, prefix)
    }

    fn stash_entries(&self, checkout: &Path) -> Result<Vec<StashEntry>, Error> {
        archive::stash_entries(checkout)
    }

    fn orphans(
        &self,
        checkout: &Path,
        kept: &[String],
        shared: bool,
        host: &Host,
    ) -> Result<Vec<String>, Error> {
        archive::orphans(checkout, kept, shared, host)
    }

    fn large_files(&self, checkout: &Path, most: u64) -> Result<Vec<LargeFile>, Error> {
        concealed::large_files(checkout, most)
    }

    fn wip_trees(
        &self,
        checkout: &Path,
        index: &Path,
        left_out: &[String],
    ) -> Result<WipTrees, Error> {
        archive::wip_trees(checkout, index, left_out)
    }

    fn write_wip(
        &self,
        checkout: &Path,
        index: &Path,
        left_out: &[String],
        time: u64,
        host: &Host,
    ) -> Result<WipCommits, Error> {
        archive::write_wip(checkout, index, left_out, time, &host.wip_message(), host)
    }

    fn tree_of(&self, dir: &Path, commit: &str) -> Result<String, Error> {
        archive::tree_of(dir, commit)
    }

    fn apply_wip(&self, checkout: &Path, wip: &WipCommits) -> Result<(), Error> {
        archive::apply_wip(checkout, wip)
    }

    fn store_stash(&self, checkout: &Path, commit: &str, message: &str) -> Result<(), Error> {
        archive::store_stash(checkout, commit, message)
    }

    fn create_ref(&self, dir: &Path, reference: &str, object: &str) -> Result<bool, Error> {
        archive::create_ref(dir, reference, object)
    }

    fn submodule_paths(&self, checkout: &Path) -> Result<Vec<String>, Error> {
        concealed::submodule_paths(checkout)
    }

    fn delete_ref(&self, holder: RefHolder<'_>, reference: &str) -> Result<(), Error> {
        archive::delete_ref(holder, reference)
    }

    fn resolve_commit(
        &self,
        holder: RefHolder<'_>,
        revision: &str,
    ) -> Result<Option<String>, Error> {
        archive::resolve_commit(holder, revision)
    }

    fn concealed(&self, checkout: &Path, host: &Host) -> Result<Concealed, Error> {
        concealed::concealed(checkout, host)
    }

    fn local_names(&self, checkout: &Path, source: Option<&Path>) -> Result<LocalNames, Error> {
        concealed::local_names(checkout, source)
    }

    fn remove_origin(&self, checkout: &Path) -> Result<(), Error> {
        archive::remove_origin(checkout)
    }

    fn local_only_commits(
        &self,
        dir: &Path,
        revision: &str,
        host: &Host,
    ) -> Result<Vec<String>, Error> {
        archive::local_only_commits(dir, revision, host)
    }

    fn upstream(&self, checkout: &Path, branch: &str) -> Result<Option<String>, Error> {
        archive::upstream(checkout, branch)
    }

    fn upstream_remote(&self, checkout: &Path, branch: &str) -> Result<Option<String>, Error> {
        archive::upstream_remote(checkout, branch)
    }

    fn set_upstream(
        &self,
        checkout: &Path,
        branch: &str,
        remote: &str,
        merge: &str,
    ) -> Result<(), Error> {
        archive::set_upstream(checkout, branch, remote, merge)
    }

    fn repair_checkout(&self, repository: &Path, checkout: &Path) -> Result<(), Error> {
        archive::repair_checkout(repository, checkout)
    }

    fn add_detached_checkout(
        &self,
        repository: &Path,
        checkout: &Path,
        commit: &str,
    ) -> Result<String, Error> {
        archive::add_detached_checkout(repository, checkout, commit)
    }

    fn detach_head(&self, checkout: &Path, commit: &str) -> Result<String, Error> {
        archive::detach_head(checkout, commit)
    }
}
