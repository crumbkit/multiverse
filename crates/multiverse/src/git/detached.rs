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

use crumbkit_process::{Capture, Input, OverLimit, RunError, RunOptions, Scope, Zeroizing};

use super::origin_holds::OriginHolds;
use super::unpushed::Upstream;
use super::{
    Finished, GIT, Git, LOCAL_DEADLINE, MOST_OUTPUT_BYTES, Reads, concealed, lines, unpushed,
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
        let origin = OriginHolds::of(dir, host)?;
        detached_commits(Reads::found_from(dir), Upstream::Origin(&origin))
    }

    fn head_reflog(&self, dir: &Path) -> Result<Vec<String>, Error> {
        reflog(Reads::found_from(dir), &["HEAD".to_owned()])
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

/// Returns the commit of each entry in the reflogs of `refs` in the
/// repository of `reads`. `git log -g` would read the person's `log` settings, of
/// which `log.showSignature` runs a program for each entry. `git rev-list`
/// reads none of them.
fn reflog(reads: Reads<'_>, refs: &[String]) -> Result<Vec<String>, Error> {
    let mut args: Vec<String> = ["rev-list", "--walk-reflogs"].map(str::to_owned).to_vec();
    args.extend(refs.iter().cloned());
    args.push("--".to_owned());
    let logged = reads.run_ok(&args, "rev-list")?;
    Ok(lines(&logged))
}

/// Returns the commits made on a detached `HEAD` in the repository
/// of `reads` that nothing else holds, which deleting the clone loses and git
/// itself warns about when `HEAD` leaves them.
///
/// A commit counts when only the reflog of `HEAD` holds it: the reflog of
/// no local branch holds it or a descendant of it, and no branch, tag,
/// note or commit of `upstream` holds it. A commit that was rewritten on a
/// branch, by `git rebase`, `git commit --amend` or `git reset`, is in the
/// branch's reflog and was given up on purpose, so it does not count. A
/// commit whose patch matches a commit that `upstream` or a local branch
/// holds, such as one that was cherry-picked onto the branch, does not
/// count either.
pub(super) fn detached_commits(
    reads: Reads<'_>,
    upstream: Upstream<'_>,
) -> Result<Vec<String>, Error> {
    let args = ["for-each-ref", "--format=%(refname)", "refs/heads"];
    let branches = reads.run_ok(&args, "for-each-ref")?;
    let branches = lines(&branches);
    let on_branches = if branches.is_empty() {
        Vec::new()
    } else {
        reflog(reads, &branches)?
    };
    let mut only_head: Vec<String> = reflog(reads, &["HEAD".to_owned()])?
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
    let input = upstream.name_in(&mut args, "^");
    args.extend(on_branches);
    args.push("--".to_owned());
    let candidates = lines(&reads.run_fed_ok(&args, input, "rev-list")?);
    if candidates.is_empty() {
        return Ok(candidates);
    }
    let mut args: Vec<String> = ["log", "--no-show-signature", "--no-walk", "--format=%ct"]
        .map(str::to_owned)
        .to_vec();
    args.extend(candidates.iter().cloned());
    args.push("--".to_owned());
    let oldest = reads
        .run_ok(&args, "log")?
        .lines()
        .filter_map(|line| line.trim().parse::<i64>().ok())
        .min()
        .unwrap_or(0);
    let mut args: Vec<String> = vec!["--no-walk".to_owned()];
    args.extend(candidates.iter().cloned());
    let patches = patch_ids(reads, &args, None)?;
    let mut args = vec![
        format!("--max-age={}", oldest.saturating_sub(COPY_MARGIN).max(0)),
        "--branches".to_owned(),
    ];
    let input = upstream.name_in(&mut args, "");
    let known = patch_ids(reads, &args, input)?;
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
/// `revisions` and `input`, when given, on its standard input in the repository
/// of `reads`, by commit. A merge and a commit
/// that changes nothing have no patch ID and are left out, and a log that fails
/// gives none, so each commit then counts as one of its own. mxv copies the
/// output of `git log -p` into the input of `git patch-id` through a pipe,
/// as it reads it, and keeps none of it.
fn patch_ids(
    reads: Reads<'_>,
    revisions: &[String],
    input: Option<Vec<u8>>,
) -> Result<HashMap<String, String>, Error> {
    patch_ids_within(
        reads.dir(),
        patch_id_commands(reads, revisions),
        input,
        LOCAL_DEADLINE,
    )
}

/// Runs `commands`, the log and the patch-id command of [`patch_ids`], in
/// `dir` until `deadline`, with `input`, when given, for the log, and returns the
/// patch ID of each commit.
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
    input: Option<Vec<u8>>,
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
        .stdin(input.map_or(Input::Null, |input| Input::Bytes(Zeroizing::new(input))))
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
    // A log that failed, such as one of a commit whose contents the repository
    // lacks, can end inside a patch, so none of its patch IDs count.
    if !produced?.success() {
        return Ok(HashMap::new());
    }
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
/// from [`Reads`], so neither fetches an object or lets ssh ask a question.
pub(super) fn patch_id_commands(reads: Reads<'_>, revisions: &[String]) -> [Command; 2] {
    let mut log = reads.command();
    log.args([
        "log",
        "--no-show-signature",
        "-p",
        "--no-merges",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        // A changed submodule shows as its two commits, whatever the config
        // says, so git looks at nothing in the submodule.
        "--submodule=short",
        "--pretty=medium",
    ])
    .args(revisions)
    .arg("--");
    let mut patch_id = reads.command();
    patch_id.args(["patch-id", "--stable"]);
    [log, patch_id]
}
