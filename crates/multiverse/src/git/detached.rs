//! Finding the commits that only the reflog of a detached `HEAD` holds.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crumbkit_process::{Capture, Input, OverLimit, RunError, RunOptions, Scope};

use super::ssh::git_command;
use super::unpushed::Upstream;
use super::{
    Finished, GIT, Git, LOCAL_DEADLINE, MOST_OUTPUT_BYTES, concealed, lines, run_ok, unpushed,
};
use crate::backend::{
    Concealed, FindsRewritten, HeldCommits, LocalNames, Repositories, RepositorySearch, Rewritten,
    SubmoduleWork,
};
use crate::clock::deadline_in;
use crate::error::Error;
use crate::host::Host;
use crate::process::ran_to_its_end;

impl FindsRewritten for Git {
    fn rewritten(&self, dir: &Path, skip: &[String], scratch: &Path) -> Result<Rewritten, Error> {
        concealed::rewritten(dir, skip, scratch)
    }

    fn worktree_names(&self, dir: &Path) -> Result<LocalNames, Error> {
        concealed::worktree_names(dir)
    }

    fn detached_commits(&self, dir: &Path, host: &Host) -> Result<Vec<String>, Error> {
        detached_commits(dir, Upstream::Origin(host))
    }

    fn head_reflog(&self, dir: &Path) -> Result<Vec<String>, Error> {
        reflog(dir, &["HEAD".to_owned()])
    }

    fn apart_commits(&self, dir: &Path, host: &Host) -> Result<Concealed, Error> {
        concealed::apart_commits(dir, host)
    }

    fn held_commits(
        &self,
        clone: Option<&Path>,
        apart: &[SubmoduleWork],
        host: &Host,
    ) -> Result<Vec<HeldCommits>, Error> {
        unpushed::held_commits(clone, apart, host)
    }

    fn untracked_repositories(&self, search: RepositorySearch<'_>) -> Result<Repositories, Error> {
        concealed::untracked_repositories(search)
    }
}

/// How far before the oldest detached commit [`detached_commits`] looks for
/// a copy of it, in seconds, so a clock that was a little wrong when the
/// copy was made does not hide it.
const COPY_MARGIN: i64 = 24 * 60 * 60;

/// Returns the commit of each entry in the reflogs of `refs` in the git
/// directory `dir`. `git log -g` would read the person's `log` settings, of
/// which `log.showSignature` runs a program for each entry. `git rev-list`
/// reads none of them.
fn reflog(dir: &Path, refs: &[String]) -> Result<Vec<String>, Error> {
    let mut args: Vec<String> = ["rev-list", "--walk-reflogs"].map(str::to_owned).to_vec();
    args.extend(refs.iter().cloned());
    args.push("--".to_owned());
    let logged = run_ok(dir, &args, "rev-list", LOCAL_DEADLINE)?;
    Ok(lines(&logged))
}

/// Returns the commits made on a detached `HEAD` in the git directory
/// `dir` that nothing else holds, which deleting the clone loses and git
/// itself warns about when `HEAD` leaves them.
///
/// A commit counts when only the reflog of `HEAD` holds it: the reflog of
/// no local branch holds it or a descendant of it, and no branch, tag,
/// note or copy of `upstream` holds it. A commit that was rewritten on a
/// branch, by `git rebase`, `git commit --amend` or `git reset`, is in the
/// branch's reflog and was given up on purpose, so it does not count. A
/// commit whose patch matches a commit that `upstream` or a local branch
/// holds, such as one that was cherry-picked onto the branch, does not
/// count either.
pub(super) fn detached_commits(dir: &Path, upstream: Upstream<'_>) -> Result<Vec<String>, Error> {
    let branches = run_ok(
        dir,
        ["for-each-ref", "--format=%(refname)", "refs/heads"],
        "for-each-ref",
        LOCAL_DEADLINE,
    )?;
    let branches = lines(&branches);
    let on_branches = if branches.is_empty() {
        Vec::new()
    } else {
        reflog(dir, &branches)?
    };
    let mut only_head: Vec<String> = reflog(dir, &["HEAD".to_owned()])?
        .into_iter()
        .filter(|commit| !on_branches.contains(commit))
        .collect();
    only_head.sort_unstable();
    only_head.dedup();
    if only_head.is_empty() {
        return Ok(Vec::new());
    }
    let mut args: Vec<String> = ["rev-list", "--ignore-missing"].map(str::to_owned).to_vec();
    args.extend(only_head);
    args.extend(["--not", "--branches", "--tags", "--glob=refs/notes/*"].map(str::to_owned));
    args.extend(upstream.branches());
    args.extend(on_branches);
    args.push("--".to_owned());
    let candidates = lines(&run_ok(dir, &args, "rev-list", LOCAL_DEADLINE)?);
    if candidates.is_empty() {
        return Ok(candidates);
    }
    let mut args: Vec<String> = ["log", "--no-show-signature", "--no-walk", "--format=%ct"]
        .map(str::to_owned)
        .to_vec();
    args.extend(candidates.iter().cloned());
    args.push("--".to_owned());
    let oldest = run_ok(dir, &args, "log", LOCAL_DEADLINE)?
        .lines()
        .filter_map(|line| line.trim().parse::<i64>().ok())
        .min()
        .unwrap_or(0);
    let mut args: Vec<String> = vec!["--no-walk".to_owned()];
    args.extend(candidates.iter().cloned());
    let patches = patch_ids(dir, &args)?;
    let mut args = vec![
        format!("--max-age={}", oldest.saturating_sub(COPY_MARGIN).max(0)),
        "--branches".to_owned(),
    ];
    args.extend(upstream.branches());
    let known = patch_ids(dir, &args)?;
    let known: Vec<&String> = known.values().collect();
    Ok(candidates
        .into_iter()
        .filter(|commit| {
            patches
                .get(commit)
                .is_none_or(|patch| !known.contains(&patch))
        })
        .collect())
}

/// Returns the stable patch ID of each commit that `git log` lists with
/// `revisions` in the git directory `dir`, by commit. A merge and a commit
/// that changes nothing have no patch ID and are left out. mxv copies the
/// output of `git log -p` into the input of `git patch-id` through a pipe,
/// as it reads it, and keeps none of it.
fn patch_ids(dir: &Path, revisions: &[String]) -> Result<HashMap<String, String>, Error> {
    patch_ids_within(dir, patch_id_commands(dir, revisions), LOCAL_DEADLINE)
}

/// Runs `commands`, the log and the patch-id command of [`patch_ids`], in
/// `dir` until `deadline`, and returns the patch ID of each commit.
///
/// crumbkit-process runs each command in a process group of its own, the
/// patch-id command on a thread of its own, and kills each group at the
/// deadline or once its command has exited, so a git that started a child
/// of its own leaves nothing running. The patch-id command reads the read
/// end of a pipe, and a copy of the log's standard output writes into the
/// write end, which closes once the log's run returns, so `git patch-id`
/// then reads the end of its input. A log that misses the deadline gives
/// [`Error::TimedOut`] even when `git patch-id` then ends by itself,
/// because its input was cut short.
pub(super) fn patch_ids_within(
    dir: &Path,
    commands: [Command; 2],
    deadline: Duration,
) -> Result<HashMap<String, String>, Error> {
    let [log, patch_id] = commands;
    let unstartable = |source| Error::ProgramMissing {
        program: GIT,
        source,
    };
    let timed_out = || Error::TimedOut {
        operation: "patch-id",
        dir: dir.to_path_buf(),
        deadline,
    };
    let (reader, writer) = std::io::pipe().map_err(unstartable)?;
    let until = deadline_in(deadline);
    let most = usize::try_from(MOST_OUTPUT_BYTES).unwrap_or(usize::MAX);
    let kept = || Capture::whole(most).over(OverLimit::Sink);
    let consumer = RunOptions::new()
        .stdin(Input::File(Arc::new(File::from(OwnedFd::from(reader)))))
        .stdout(kept())
        .stderr(kept())
        .scope(Scope::Group)
        .deadline(until);
    let consumer = thread::Builder::new()
        .name("mxv-patch-id".to_owned())
        .spawn(move || {
            #[expect(
                clippy::disallowed_methods,
                reason = "crates/multiverse/src/git/detached.rs belongs to the module that starts processes (PROC-1)"
            )]
            let ran = crumbkit_process::run(patch_id, &consumer);
            // The settings hold mxv's read end of the pipe, which closes
            // here, so a log that still writes gets an error at once.
            drop(consumer);
            ran
        })
        .map_err(unstartable)?;
    let producer = RunOptions::new()
        .stdout(Capture::tail(0))
        .stdout_copy(move |piece| {
            // A patch-id command that has ended reads no more, and the
            // log's piece is dropped.
            let _ = (&writer).write_all(piece);
        })
        .stderr(Capture::discard())
        .scope(Scope::Group)
        .deadline(until);
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/git/detached.rs belongs to the module that starts processes (PROC-1)"
    )]
    let produced = crumbkit_process::run(log, &producer);
    // The copy holds the write end of the pipe, so `git patch-id` reads the
    // end of its input once the settings drop.
    drop(producer);
    let consumed = consumer.join();
    let produced = match produced {
        Ok(finished) => ran_to_its_end(&finished).ok_or_else(timed_out),
        Err(RunError::Start(source)) => return Err(unstartable(source)),
        Err(_) => Err(timed_out()),
    };
    let finished = match consumed {
        Ok(Ok(finished)) => finished,
        Ok(Err(RunError::Start(source))) => return Err(unstartable(source)),
        Ok(Err(_)) | Err(_) => return Err(timed_out()),
    };
    let status = ran_to_its_end(&finished).ok_or_else(timed_out)?;
    // The log's own exit status does not count, as `git patch-id` reports
    // what it read, but a log cut short at the deadline does.
    produced?;
    let (stdout, stderr) = finished.into_output();
    let finished = Finished {
        status,
        stdout: String::from_utf8_lossy(stdout.bytes()).into_owned(),
        stderr: String::from_utf8_lossy(stderr.bytes()).into_owned(),
    };
    let listed = finished.ok("patch-id", dir)?;
    Ok(listed
        .lines()
        .filter_map(|line| {
            let (patch, commit) = line.split_once(' ')?;
            Some((commit.to_owned(), patch.to_owned()))
        })
        .collect())
}

/// Returns the two commands of [`patch_ids`]: `git log -p` with
/// `revisions`, and `git patch-id --stable`, whose standard input
/// [`patch_ids_within`] connects to the log's standard output. Both come
/// from [`git_command`], so neither can let ssh ask a question.
pub(super) fn patch_id_commands(dir: &Path, revisions: &[String]) -> [Command; 2] {
    let mut log = git_command(dir);
    // As in every other command, git asks no file system monitor.
    log.args([
        "-c",
        "core.fsmonitor=false",
        "log",
        "--no-show-signature",
        "-p",
        "--no-merges",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--pretty=medium",
    ])
    .args(revisions)
    .arg("--");
    let mut patch_id = git_command(dir);
    patch_id.args(["patch-id", "--stable"]);
    [log, patch_id]
}
