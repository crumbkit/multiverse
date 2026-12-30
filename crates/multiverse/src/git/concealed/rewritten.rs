//! Which files of a checkout git would write with other bytes than they hold
//! now, once it has stored them and checked them out again.
//!
//! A `.gitattributes` or the git configuration can make git convert line
//! endings, `$Id$` text or an encoding, and can name a filter program. git
//! stores the converted bytes, so a file whose conversion does not undo itself
//! comes back changed.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::unchanged::{Endings, rules_of, unchanged_candidates};
use super::{listed_paths, uncommitted_paths};
use crate::backend::Rewritten;
use crate::error::Error;
use crate::git::archive::index_file;
use crate::git::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, run, run_fed, run_ok, trimmed,
};
use crate::store;

/// The attributes that make git convert a file, and the one that names a
/// filter program. `crlf` is the older name of `text`.
pub(super) const CONVERTING: [&str; 6] = [
    "text",
    "crlf",
    "eol",
    "ident",
    "working-tree-encoding",
    FILTER,
];

/// The attribute that names a filter program.
pub(super) const FILTER: &str = "filter";

/// Returns the files of `checkout` that git can write with other bytes, as
/// [`FindsRewritten::rewritten`](crate::backend::FindsRewritten::rewritten)
/// describes.
pub(in crate::git) fn rewritten(
    checkout: &Path,
    left_out: &[String],
    scratch: &Path,
) -> Result<Rewritten, Error> {
    let defined = defined_filters(checkout)?;
    let uncommitted: Vec<String> = uncommitted_paths(checkout)?
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| !left_out.contains(path))
        .collect();
    Ok(Rewritten {
        converted: converted_files(checkout, &uncommitted, &defined, scratch)?,
        filtered: filtered_files(checkout, &defined)?,
        late_attributes: late_attributes(checkout, &uncommitted)?,
        uncommitted,
    })
}

/// Returns `paths` as git reads a list with `-z` from its standard input.
fn listed<'a>(paths: impl IntoIterator<Item = &'a String>) -> Vec<u8> {
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    input
}

/// Returns each path of `paths` in `checkout` with each of `attributes` that is
/// set for it, and its value.
pub(super) fn attributes(
    checkout: &Path,
    paths: &[String],
    attributes: &[&str],
) -> Result<Vec<(String, String, String)>, Error> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["check-attr", "-z", "--stdin"];
    args.extend(attributes);
    let printed = run_fed(
        checkout,
        args,
        &[],
        Some(listed(paths)),
        "check-attr",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("check-attr", checkout)?;
    let mut fields = printed.split('\0');
    let mut found = Vec::new();
    while let (Some(path), Some(attribute), Some(value)) =
        (fields.next(), fields.next(), fields.next())
    {
        if value != "unspecified" {
            found.push((path.to_owned(), attribute.to_owned(), value.to_owned()));
        }
    }
    Ok(found)
}

/// Returns the name of each filter for which the git configuration that
/// `checkout` reads defines a program.
fn defined_filters(checkout: &Path) -> Result<BTreeSet<String>, Error> {
    let keys = run(
        checkout,
        [
            "config",
            "-z",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process)$",
        ],
        "config",
        LOCAL_DEADLINE,
    )?;
    // git exits with 1 when no key matches.
    if keys.status.code() == Some(1) {
        return Ok(BTreeSet::new());
    }
    Ok(keys
        .ok("config", checkout)?
        .split('\0')
        .filter_map(|key| key.strip_prefix("filter.")?.rsplit_once('.'))
        .map(|(name, _)| name.to_owned())
        .collect())
}

/// Reports whether `path` in `checkout` is a regular file.
pub(super) fn is_file(checkout: &Path, path: &str) -> bool {
    fs::symlink_metadata(checkout.join(path)).is_ok_and(|metadata| metadata.is_file())
}

/// Returns each regular file of `checkout`, tracked or untracked and not
/// ignored, to which a filter applies that the git configuration defines. It
/// runs no filter, so it cannot tell whether the filter changes the file, and
/// git status calls a file clean whose filtered bytes did not change. Without
/// a defined filter it reads the configuration alone.
fn filtered_files(checkout: &Path, defined: &BTreeSet<String>) -> Result<Vec<String>, Error> {
    if defined.is_empty() {
        return Ok(Vec::new());
    }
    let mut paths = listed_paths(checkout, &["ls-files", "-z"])?;
    paths.extend(listed_paths(
        checkout,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?);
    let mut found: Vec<String> = attributes(checkout, &paths, &[FILTER])?
        .into_iter()
        .filter(|(path, _, filter)| defined.contains(filter) && is_file(checkout, path))
        .map(|(path, ..)| path)
        .collect();
    found.sort_unstable();
    found.dedup();
    Ok(found)
}

/// Returns each regular file of `checkout` for which git stores bytes that it
/// checks out again as other ones than the file holds: those of `uncommitted`,
/// and the unchanged ones, which git status calls clean whatever their line
/// endings are. It has git store the files and write them again below
/// `scratch`, which it makes, and compares the bytes, so it changes neither the
/// checkout nor its repository. A file with a defined filter is left out,
/// because [`filtered_files`] names it, so no filter runs. It does so only for
/// the files that an attribute or the configuration can convert.
fn converted_files(
    checkout: &Path,
    uncommitted: &[String],
    defined: &BTreeSet<String>,
    scratch: &Path,
) -> Result<Vec<String>, Error> {
    let endings = Endings::of(checkout)?;
    let changed: BTreeSet<&String> = uncommitted.iter().collect();
    let mut tracked = listed_paths(checkout, &["ls-files", "-z"])?;
    tracked.retain(|path| !changed.contains(path));
    let rules = rules_of(checkout, &tracked, defined)?;
    let mut candidates = unchanged_candidates(checkout, &tracked, &rules, &endings)?;
    let rules = rules_of(checkout, uncommitted, defined)?;
    let converts = |path: &&String| {
        let rules = rules.get(*path);
        let reached = endings.by_default
            || rules
                .is_some_and(|rules| rules.encoded || rules.text.is_some() || rules.eol.is_some());
        reached && !rules.is_some_and(|rules| rules.filtered) && is_file(checkout, path)
    };
    candidates.extend(uncommitted.iter().filter(converts).cloned());
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let written = write_again(checkout, &candidates, scratch)?;
    let mut converted = Vec::new();
    for path in candidates {
        let read = |at: &Path| {
            store::read(at).map_err(|source| Error::StateUnreadable {
                path: at.to_path_buf(),
                source,
            })
        };
        let again = written.join(&path);
        if !again.is_file() || read(&checkout.join(&path))? != read(&again)? {
            converted.push(path);
        }
    }
    Ok(converted)
}

/// Returns each `.gitattributes` of `checkout` that git ignores and that lies in
/// a directory above one of `uncommitted`, so its rules reach the file. A
/// restore writes an ignored file only after it has checked the others out.
fn late_attributes(checkout: &Path, uncommitted: &[String]) -> Result<Vec<String>, Error> {
    let above = uncommitted
        .iter()
        .flat_map(|path| Path::new(path).ancestors().skip(1));
    let above: BTreeSet<&Path> = above.collect();
    let files: Vec<String> = above
        .into_iter()
        .map(|dir| dir.join(".gitattributes").to_string_lossy().into_owned())
        .filter(|path| is_file(checkout, path))
        .collect();
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let ignored = run_fed(
        checkout,
        ["check-ignore", "-z", "--stdin"],
        &[],
        Some(listed(&files)),
        "check-ignore",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?;
    // git exits with 1 when it ignores none of them.
    if ignored.status.code() == Some(1) {
        return Ok(Vec::new());
    }
    let ignored = ignored.ok("check-ignore", checkout)?;
    let paths = ignored.split('\0').filter(|path| !path.is_empty());
    Ok(paths.map(str::to_owned).collect())
}

/// The configuration that keeps the commands of the comparison from running a
/// hook or a file system monitor of the person, and from ending at a
/// conversion that git cannot undo.
const QUIETLY: [&str; 6] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.safecrlf=false",
];

/// Has git store `paths` of `checkout` and check them out again, and returns
/// the directory below `scratch` that holds them. The index starts as a copy of
/// the checkout's own, because git keeps the line endings of a file whose
/// stored version has the same ones. The objects go into a store below
/// `scratch` that borrows from the checkout's.
fn write_again(checkout: &Path, paths: &[String], scratch: &Path) -> Result<PathBuf, Error> {
    let own = trimmed(&run_ok(
        checkout,
        ["rev-parse", "--git-path", "objects"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?);
    let own = checkout.join(own);
    let (index, objects, out) = (
        scratch.join("index"),
        scratch.join("objects"),
        scratch.join("files"),
    );
    store::private_dir(scratch)?;
    store::private_dir(&objects.join("info"))?;
    store::private_dir(&out)?;
    // A line of this file ends the path, where a variable would split it at a
    // colon.
    let borrowed = format!("{}\n", own.display());
    store::replace_file_as(&objects.join("info/alternates"), borrowed.as_bytes(), 0o600)?;
    let held = index_file(checkout)?;
    if held.is_file() {
        store::copy_file(&held, &index, 0o600)?;
    }
    let variables: [(&str, &OsStr); 2] = [
        ("GIT_INDEX_FILE", index.as_os_str()),
        ("GIT_OBJECT_DIRECTORY", objects.as_os_str()),
    ];
    let git = |args: &[&OsStr], operation| {
        run_fed(
            checkout,
            args,
            &variables,
            Some(listed(paths)),
            operation,
            CHECKOUT_DEADLINE,
            MOST_LISTING_BYTES,
        )?
        .ok(operation, checkout)
    };
    let quietly = QUIETLY.map(OsStr::new);
    let add = ["update-index", "--add", "--replace", "-z", "--stdin"].map(OsStr::new);
    git(&[&quietly[..], &add].concat(), "update-index")?;
    let mut prefix = std::ffi::OsString::from("--prefix=");
    prefix.push(out.as_os_str());
    prefix.push("/");
    let write = ["checkout-index", "--force", "-z", "--stdin"].map(OsStr::new);
    git(
        &[&quietly[..], &write, &[prefix.as_os_str()]].concat(),
        "checkout-index",
    )?;
    Ok(out)
}

/// Returns the attribute rules of the own `info/attributes` of the clone whose
/// git directory is `dir`, without its comments, which no other clone has.
pub(super) fn attribute_rules(dir: &Path) -> Result<Vec<String>, Error> {
    super::clone_state::rules(&dir.join("info/attributes"))
}
