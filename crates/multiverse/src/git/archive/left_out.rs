//! Puts work back outside the folders of a sparse checkout, where git writes no
//! file by itself, and stores the contents that a partial clone lacks.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::path::Path;

use super::DURABLE;
use crate::backend::WipCommits;
use crate::error::Error;
use crate::git::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, MOST_OUTPUT_BYTES, run, run_fed,
    run_keeping, trimmed,
};

/// The mode of an entry that is a commit of a submodule, which the repository
/// itself does not hold.
const SUBMODULE: &str = "160000";

/// A file or submodule of the commit of the working files.
struct Entry {
    submodule: bool,
    object: String,
}

/// Reports whether `checkout` is a sparse one. A new worktree takes the sparse
/// folders of the repository that it is made from.
pub(super) fn is_sparse(checkout: &Path) -> Result<bool, Error> {
    let setting = ["--type=bool", "--get", "core.sparseCheckout"];
    Ok(config(checkout, &setting)?.is_some_and(|value| trimmed(&value) == "true"))
}

/// Reports whether `checkout` belongs to a partial clone, which lacks objects
/// that its origin holds.
fn is_partial(checkout: &Path) -> Result<bool, Error> {
    let names = r"^(extensions\.partialclone|remote\..*\.promisor)$";
    Ok(config(checkout, &["--get-regexp", names])?.is_some())
}

/// Returns what `git config` prints for `args`, or `None` when no setting
/// matches.
fn config(checkout: &Path, args: &[&str]) -> Result<Option<String>, Error> {
    let command = [&["config"], args].concat();
    let found = run(checkout, command, "config", LOCAL_DEADLINE)?;
    if found.status.code() == Some(1) {
        return Ok(None);
    }
    found.ok("config", checkout).map(Some)
}

/// Adds each entry of the commit `worktree` that differs from the commit
/// `other` to `changed`, under its name as git quotes it.
fn add_changed(
    checkout: &Path,
    other: &str,
    worktree: &str,
    changed: &mut BTreeMap<String, Entry>,
) -> Result<(), Error> {
    // Without `-z` git quotes a name that is not plain ASCII, and reads the
    // quoted name back, so a name that is not UTF-8 passes unchanged.
    let command = ["-c", "core.quotePath=true", "diff-tree", "-r", "--raw"];
    let options = ["--no-abbrev", "--no-renames", "--diff-filter=d"];
    let compared = run_keeping(
        checkout,
        [&command[..], &options, &[other, worktree]].concat(),
        "diff-tree",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?;
    let listed = compared.ok("diff-tree", checkout)?;
    let failed = |message: String| Error::CommandFailed {
        operation: "diff-tree",
        dir: checkout.to_path_buf(),
        code: None,
        message,
    };
    // A file that a cut list lacks would be lost with the archive.
    if u64::try_from(listed.len()).unwrap_or(u64::MAX) >= MOST_LISTING_BYTES {
        return Err(failed(format!(
            "the names of the changed files take {MOST_LISTING_BYTES} bytes or more, and mxv reads no longer list"
        )));
    }
    for line in listed.lines() {
        // A line is `:<old mode> <mode> <old object> <object> <status>`, a tab
        // and the name.
        let entry = line.split_once('\t').and_then(|(about, name)| {
            let mut fields = about.split(' ').skip(1);
            let submodule = fields.next()? == SUBMODULE;
            let object = fields.nth(1)?.to_owned();
            Some((name.to_owned(), Entry { submodule, object }))
        });
        let Some((name, entry)) = entry else {
            return Err(failed("git printed a line that names no file".to_owned()));
        };
        changed.insert(name, entry);
    }
    Ok(())
}

/// Returns those of `objects` that the partial clone of `checkout` lacks, or
/// cannot read.
fn missing<'a>(
    checkout: &Path,
    objects: impl Iterator<Item = &'a str>,
) -> Result<HashSet<String>, Error> {
    let described = run_fed(
        checkout,
        ["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        &[("GIT_NO_LAZY_FETCH", OsStr::new("1"))],
        Some(on_lines(objects)),
        "cat-file",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("cat-file", checkout)?;
    Ok(described
        .lines()
        .filter_map(|line| line.strip_suffix(" missing"))
        .map(str::to_owned)
        .collect())
}

/// Returns each of `items` on a line of its own.
fn on_lines<'a>(items: impl Iterator<Item = &'a str>) -> Vec<u8> {
    let mut lines = String::new();
    for item in items {
        lines.push_str(item);
        lines.push('\n');
    }
    lines.into_bytes()
}

/// Stores the contents of each file on disk whose entry in the index names an
/// object that the partial clone of `checkout` lacks. git stores nothing for a
/// file that equals its entry, and fetches the object, or fails, when it writes
/// the tree. An entry that is a symbolic link is left to git, and so is one
/// whose file is gone or is no regular file any more, because git replaces it.
pub(super) fn store(checkout: &Path) -> Result<(), Error> {
    if !is_partial(checkout)? {
        return Ok(());
    }
    let list = |operation: &'static str, options: &[&str]| {
        let command = [&["-c", "core.quotePath=true", operation], options].concat();
        run_keeping(
            checkout,
            command,
            operation,
            LOCAL_DEADLINE,
            MOST_LISTING_BYTES,
        )?
        .ok(operation, checkout)
    };
    // A line is `<tag> <mode> <object> <stage>`, a tab and the name. The tag `S`
    // is that of an entry that git left out of the working files.
    let listed = list("ls-files", &["-t", "--stage"])?;
    let on_disk: Vec<(&str, &str)> = listed
        .lines()
        .filter(|line| !line.starts_with('S'))
        .filter_map(|line| line.split_once('\t'))
        .filter_map(|(about, name)| {
            let mut fields = about.split(' ').skip(1);
            let file = fields.next()?.starts_with("100");
            file.then_some((fields.next()?, name))
        })
        .collect();
    let lacking = missing(checkout, on_disk.iter().map(|(object, _)| *object))?;
    if lacking.is_empty() {
        return Ok(());
    }
    let deleted = list("ls-files", &["--deleted"])?;
    // `ls-files --deleted` lacks a file that a directory or a link replaced.
    let kinds = [
        "--name-only",
        "--no-renames",
        "--diff-filter=DT",
        "--ignore-submodules=dirty",
    ];
    let replaced = list("diff-files", &kinds)?;
    let gone: HashSet<&str> = deleted.lines().chain(replaced.lines()).collect();
    let names = on_disk
        .iter()
        .filter(|(object, name)| lacking.contains(*object) && !gone.contains(name))
        .map(|(_, name)| *name);
    run_fed(
        checkout,
        ["-c", DURABLE, "hash-object", "-w", "--stdin-paths"],
        &[],
        Some(on_lines(names)),
        "hash-object",
        CHECKOUT_DEADLINE,
        MOST_OUTPUT_BYTES,
    )?
    .ok("hash-object", checkout)
    .map(drop)
}

/// Writes each file of the working files of `wip` that differs from `HEAD` or
/// from the index of `wip`, also outside the sparse folders. The index of the
/// sparse checkout at `checkout` holds the entries of the working files. The
/// other files outside the folders stay left out, and nothing is fetched.
pub(super) fn write(checkout: &Path, wip: &WipCommits) -> Result<(), Error> {
    let mut unstaged = BTreeMap::new();
    add_changed(checkout, &wip.index, &wip.worktree, &mut unstaged)?;
    let mut changed = BTreeMap::new();
    add_changed(checkout, "HEAD", &wip.worktree, &mut changed)?;
    if is_partial(checkout)? {
        // The archive stored the contents of each changed file that was on
        // disk, as [`store`] says, so a staged file without them was not
        // there. A file that differs from the index was, so writing it fails
        // when git cannot read its object, and the archive stays.
        let files = changed.values().filter(|entry| !entry.submodule);
        let lacking = missing(checkout, files.map(|entry| entry.object.as_str()))?;
        changed.retain(|_, entry| entry.submodule || !lacking.contains(&entry.object));
    }
    changed.append(&mut unstaged);
    let names = on_lines(changed.keys().map(String::as_str));
    let feed = |args: &[&str], operation| {
        run_fed(
            checkout,
            args,
            &[],
            Some(names.clone()),
            operation,
            CHECKOUT_DEADLINE,
            MOST_OUTPUT_BYTES,
        )?
        .ok(operation, checkout)
        .map(drop)
    };
    // git writes no file whose entry has the mark skip-worktree.
    let unmark = ["update-index", "--no-skip-worktree", "--stdin"];
    feed(&unmark, "update-index")?;
    let write = ["checkout-index", "--force", "--index", "--stdin"];
    feed(&write, "checkout-index")
}
