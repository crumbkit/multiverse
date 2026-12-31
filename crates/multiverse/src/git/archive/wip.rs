//! Commits the uncommitted work of a checkout, and puts it back.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{DURABLE, left_out};
use crate::backend::{WipCommits, WipTrees};
use crate::error::Error;
use crate::git::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, MOST_OUTPUT_BYTES, concealed, run_ok,
    run_with, trimmed,
};
use crate::host::Host;

/// Returns the path of the index file of `checkout`.
pub(in crate::git) fn index_file(checkout: &Path) -> Result<PathBuf, Error> {
    let path = run_ok(
        checkout,
        ["rev-parse", "--git-path", "index"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    // git prints the path relative to the directory it ran in, unless it
    // is absolute.
    Ok(checkout.join(trimmed(&path)))
}

/// The start of the entry that `git diff-files --raw` prints for a submodule
/// that has another commit checked out than the index names: both sides have
/// the file mode of a submodule.
const MOVED_SUBMODULE: &str = ":160000 160000 ";

/// Runs `args` in `checkout` with `index` as git's index file, and returns
/// what it printed.
fn with_index(
    checkout: &Path,
    index: &Path,
    args: &[&str],
    operation: &'static str,
    deadline: Duration,
) -> Result<String, Error> {
    run_with(
        checkout,
        args,
        &[("GIT_INDEX_FILE", index.as_os_str())],
        operation,
        deadline,
        MOST_OUTPUT_BYTES,
    )?
    .ok(operation, checkout)
}

/// Returns each path of `checkout` that `index` holds unmerged, once.
fn unmerged_paths(checkout: &Path, index: &Path) -> Result<Vec<String>, Error> {
    let listed = with_index(
        checkout,
        index,
        &["ls-files", "--unmerged", "-z"],
        "ls-files",
        LOCAL_DEADLINE,
    )?;
    let mut paths: Vec<String> = listed
        .split('\0')
        .filter_map(|entry| entry.split_once('\t').map(|(_, path)| path.to_owned()))
        .collect();
    paths.dedup();
    Ok(paths)
}

/// Sets each of `paths` in `index` to its entry in `HEAD`, or takes it out
/// when `HEAD` lacks it.
fn reset_to_head(checkout: &Path, index: &Path, paths: &[String]) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["--literal-pathspecs", "reset", "--quiet", "HEAD", "--"];
    args.extend(paths.iter().map(String::as_str));
    with_index(checkout, index, &args, "reset", LOCAL_DEADLINE).map(drop)
}

/// Stages in `index` the commit that each submodule of `checkout` has checked
/// out. `git add` leaves out a submodule that the configuration tells git to
/// ignore, and none of its options changes that, while `git update-index`
/// reads no such setting.
fn stage_moved_submodules(checkout: &Path, index: &Path) -> Result<(), Error> {
    let listed = with_index(
        checkout,
        index,
        &["diff-files", "--raw", "--ignore-submodules=dirty", "-z"],
        "diff-files",
        LOCAL_DEADLINE,
    )?;
    let mut fields = listed.split('\0');
    let mut moved = Vec::new();
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        if entry.starts_with(MOVED_SUBMODULE) {
            moved.push(path);
        }
    }
    if moved.is_empty() {
        return Ok(());
    }
    let mut args = vec!["-c", DURABLE, "update-index", "--add", "--"];
    args.extend(moved);
    with_index(checkout, index, &args, "update-index", LOCAL_DEADLINE).map(drop)
}

/// Returns the path of each submodule of `checkout` in `index` that the index does
/// not mark as unchanged, whatever is at the path now, and whether a sparse checkout
/// leaves it out.
fn unmarked_submodules(checkout: &Path, index: &Path) -> Result<Vec<(String, bool)>, Error> {
    let listed = run_with(
        checkout,
        ["ls-files", "-z", "-v", "-s"],
        &[("GIT_INDEX_FILE", index.as_os_str())],
        "ls-files",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", checkout)?;
    // A tag of `H` is that of an entry without a mark, and `S` that of one that a
    // sparse checkout leaves out. git takes the second mark away when the folder is
    // there, so it does not keep git out of the folder.
    let paths = listed.split('\0').filter_map(|entry| {
        let (tag, entry) = entry.split_once(" 160000 ")?;
        let (_, path) = entry.split_once('\t')?;
        matches!(tag, "H" | "S").then(|| (path.to_owned(), tag == "S"))
    });
    Ok(paths.collect())
}

/// Stages in `index` each of `submodules` whose folder is gone, which takes the
/// submodule out, and what else stands in its place, such as a file.
fn stage_replaced(checkout: &Path, index: &Path, submodules: &[&str]) -> Result<(), Error> {
    let (mut gone, mut other) = (Vec::new(), Vec::new());
    for &path in submodules {
        let parts: Vec<&Path> = Path::new(path).ancestors().skip(1).collect();
        let linked = parts.iter().any(|part| checkout.join(part).is_symlink());
        match fs::symlink_metadata(checkout.join(path)) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) if !linked => other.push(path),
            Ok(_) | Err(_) => gone.push(path),
        }
    }
    // This takes the entry out by its name, whatever is at the path by then.
    let remove: &[&str] = &["update-index", "--force-remove"];
    let add: &[&str] = &["-c", DURABLE, "update-index"];
    for (command, paths) in [(remove, gone), (add, other)] {
        if !paths.is_empty() {
            let args = [command, &["--"], &paths].concat();
            with_index(checkout, index, &args, "update-index", LOCAL_DEADLINE)?;
        }
    }
    Ok(())
}

/// Stages each change of the working files of `checkout` in `index`, and the
/// commit that each submodule has checked out. `git add` would read the files of
/// each submodule, and none of them goes into the commit, so the index marks the
/// submodules as unchanged meanwhile.
fn stage_all(checkout: &Path, index: &Path) -> Result<(), Error> {
    let submodules = unmarked_submodules(checkout, index)?;
    let mark = |option: &str| -> Result<(), Error> {
        if submodules.is_empty() {
            return Ok(());
        }
        let mut args = vec!["update-index", option, "--"];
        args.extend(submodules.iter().map(|(path, _)| path.as_str()));
        with_index(checkout, index, &args, "update-index", LOCAL_DEADLINE).map(drop)
    };
    mark("--assume-unchanged")?;
    // `--sparse` takes a file that exists outside the folders of a sparse
    // checkout too, which git skips otherwise. A file that the sparse
    // checkout left out keeps its entry.
    with_index(
        checkout,
        index,
        &["-c", DURABLE, "add", "--all", "--sparse"],
        "add",
        CHECKOUT_DEADLINE,
    )?;
    mark("--no-assume-unchanged")?;
    // One that a sparse checkout leaves out has no folder and keeps its entry.
    let present = submodules.iter().filter(|(_, left_out)| !left_out);
    let present: Vec<&str> = present.map(|(path, _)| path.as_str()).collect();
    stage_replaced(checkout, index, &present)?;
    stage_moved_submodules(checkout, index)
}

/// Returns the trees of the index and the working files of `checkout`,
/// written through `index`, which starts as a copy of the checkout's own
/// index file and is deleted afterwards. Each of `left_out` keeps its
/// entry in `HEAD` in both trees, so its uncommitted content is not
/// written. A path that a paused merge, rebase, cherry-pick or revert left
/// unmerged takes its entry in `HEAD` in the tree of the index, and its
/// working file, conflict markers included, in the tree of the working
/// files. The objects are synced before git reports success.
pub(in crate::git) fn wip_trees(
    checkout: &Path,
    index: &Path,
    left_out: &[String],
) -> Result<WipTrees, Error> {
    // Before the trees, because git may need the objects to write them.
    left_out::store(checkout)?;
    let own = index_file(checkout)?;
    match fs::remove_file(index) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(Error::Unwritable {
                path: index.to_path_buf(),
                source,
            });
        }
    }
    // A checkout without an index file has nothing staged.
    if own.is_file() {
        crate::store::copy_index(&own, index)?;
    }
    // A repository inside the checkout that git does not track would be
    // added as a commit id without its files. The archive refuses it, and
    // with `--force` loses it, so the commit of the working files leaves it
    // out. A pathspec on `add` itself would make git refuse a checkout with
    // skip-worktree entries, so the commit ids are taken out afterwards.
    let nested = concealed::nested(checkout)?;
    let mut unstage = vec![
        "--literal-pathspecs",
        "rm",
        "--sparse",
        "--cached",
        "--force",
        "-r",
        "--quiet",
        "--ignore-unmatch",
        "--",
    ];
    unstage.extend(nested.iter().map(|path| path.trim_end_matches('/')));
    let read = || -> Result<WipTrees, Error> {
        // write-tree refuses an index with unmerged entries.
        let mut back = unmerged_paths(checkout, index)?;
        back.extend(left_out.iter().cloned());
        reset_to_head(checkout, index, &back)?;
        let staged = with_index(
            checkout,
            index,
            &["-c", DURABLE, "write-tree"],
            "write-tree",
            LOCAL_DEADLINE,
        )?;
        stage_all(checkout, index)?;
        if !nested.is_empty() {
            with_index(checkout, index, &unstage, "rm", CHECKOUT_DEADLINE)?;
        }
        reset_to_head(checkout, index, left_out)?;
        let worktree = with_index(
            checkout,
            index,
            &["-c", DURABLE, "write-tree"],
            "write-tree",
            LOCAL_DEADLINE,
        )?;
        Ok(WipTrees {
            index: trimmed(&staged),
            worktree: trimmed(&worktree),
        })
    };
    let trees = read();
    // The copy holds nothing that the trees do not, so a failure to delete
    // it leaves only a file that the next run replaces.
    let _ = fs::remove_file(index);
    trees
}

/// Writes the commit of `tree` with `parents` and `message` in
/// `checkout`, dated `time`, and returns it. `identity` gives the commit an
/// author and a committer when git has none.
fn commit_tree(
    checkout: &Path,
    identity: &[String],
    tree: &str,
    parents: &[&str],
    message: &str,
    time: u64,
) -> Result<String, Error> {
    let mut args: Vec<String> = identity.to_vec();
    // A signature can wait for a passphrase that nobody is there to give,
    // and a signed commit would differ on a rerun.
    // The commit is synced, because for a worktree nothing copies it
    // before the checkout is deleted.
    args.extend(
        [
            "-c",
            "commit.gpgsign=false",
            "-c",
            DURABLE,
            "commit-tree",
            tree,
        ]
        .map(str::to_owned),
    );
    for parent in parents {
        args.extend(["-p".to_owned(), (*parent).to_owned()]);
    }
    args.extend(["-m".to_owned(), message.to_owned()]);
    let date = format!("@{time} +0000");
    let written = run_with(
        checkout,
        &args,
        &[
            ("GIT_AUTHOR_DATE", OsStr::new(&date)),
            ("GIT_COMMITTER_DATE", OsStr::new(&date)),
        ],
        "commit-tree",
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )?
    .ok("commit-tree", checkout)?;
    Ok(trimmed(&written))
}

/// Writes the commits of the uncommitted work of `checkout`, as
/// [`Backend::write_wip`](crate::backend::Backend::write_wip) describes.
pub(in crate::git) fn write_wip(
    checkout: &Path,
    index: &Path,
    left_out: &[String],
    time: u64,
    message: &str,
    host: &Host,
) -> Result<WipCommits, Error> {
    let trees = wip_trees(checkout, index, left_out)?;
    let head = trimmed(&run_ok(
        checkout,
        ["rev-parse", "--verify", "HEAD"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?);
    let identity = concealed::identity(checkout, host)?;
    let staged = commit_tree(checkout, &identity, &trees.index, &[&head], message, time)?;
    let worktree = commit_tree(
        checkout,
        &identity,
        &trees.worktree,
        &[&head, &staged],
        message,
        time,
    )?;
    Ok(WipCommits {
        index: staged,
        worktree,
    })
}

/// Puts the work of `wip` back into the clean checkout at `checkout`.
pub(in crate::git) fn apply_wip(checkout: &Path, wip: &WipCommits) -> Result<(), Error> {
    // The first read writes the working files and the index of the commit
    // of the working files, and the second puts back the index alone, so a
    // file that was only in the working files reads as unstaged or
    // untracked again.
    run_ok(
        checkout,
        ["read-tree", "-u", "--reset", wip.worktree.as_str()],
        "read-tree",
        CHECKOUT_DEADLINE,
    )?;
    let mut index = vec!["read-tree"];
    if left_out::is_sparse(checkout)? {
        left_out::write(checkout, wip)?;
        // This keeps the marks of the files that are still left out.
        index.push("--reset");
    }
    index.push(&wip.index);
    run_ok(checkout, index, "read-tree", LOCAL_DEADLINE).map(drop)
}
