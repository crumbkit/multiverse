//! Finds the objects that `origin` does not hold, for the expiry of an
//! archive. Every doubt is an error or counts as not held, because the caller
//! deletes an object that `origin` holds.

use super::archive::refs_under;
use super::{LOCAL_DEADLINE, run_in_holder, run_with_input, trimmed};
use crate::backend::RefHolder;
use crate::error::Error;
use crate::printable::in_quotes;

/// The most objects that one command line names.
const MOST_NAMED: usize = 500;

/// The option that makes git read each commit's own parents, so a
/// replacement reference of a person's repository joins no commit to a branch
/// of `origin`.
const OWN_PARENTS: &str = "--no-replace-objects";

/// Returns the options that name every reference of `origin` in the
/// repository of `holder`.
const fn origin(holder: RefHolder<'_>) -> &'static [&'static str] {
    match holder {
        RefHolder::Mirror(_) => &["--branches", "--tags"],
        RefHolder::Repository(_) => &["--remotes=origin"],
    }
}

/// Returns the failure of the lookup of an object in `holder`.
fn failed(holder: RefHolder<'_>, message: String) -> Error {
    Error::CommandFailed {
        operation: "cat-file",
        dir: holder.path().to_path_buf(),
        code: None,
        message,
    }
}

/// Reports whether `object` is a full object id, so git reads it as no
/// option and no reference.
fn is_object_id(object: &str) -> bool {
    matches!(object.len(), 40 | 64)
        && object
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Returns whether each of `objects` is a commit.
fn are_commits(holder: RefHolder<'_>, objects: &[String]) -> Result<Vec<bool>, Error> {
    if let Some(strange) = objects.iter().find(|object| !is_object_id(object)) {
        return Err(failed(
            holder,
            format!("{} is not an object id", in_quotes(strange)),
        ));
    }
    let mut args = Vec::new();
    if let RefHolder::Mirror(_) = holder {
        args.push("--git-dir=.");
    }
    args.extend([
        OWN_PARENTS,
        "cat-file",
        "--batch-check=%(objectname) %(objecttype)",
    ]);
    let mut input = objects.join("\n");
    input.push('\n');
    let listed = run_with_input(
        holder.path(),
        args,
        input.into_bytes(),
        "cat-file",
        LOCAL_DEADLINE,
    )?
    .ok("cat-file", holder.path())?;
    let mut lines = listed.lines();
    objects
        .iter()
        .map(|object| {
            let kind = lines
                .next()
                .and_then(|line| line.strip_prefix(object.as_str()))
                .map(str::trim);
            match kind {
                Some("commit") => Ok(true),
                Some("tag" | "tree" | "blob") => Ok(false),
                _ => Err(failed(
                    holder,
                    format!("git does not hold the object {}", in_quotes(object)),
                )),
            }
        })
        .collect()
}

/// Reports whether a commit that one of `commits` reaches is one that no
/// reference of `origin` reaches.
fn any_unheld(holder: RefHolder<'_>, commits: &[String]) -> Result<bool, Error> {
    let mut args = vec![OWN_PARENTS, "rev-list", "--max-count=1"];
    args.extend(commits.iter().map(String::as_str));
    args.push("--not");
    args.extend(origin(holder));
    args.push("--");
    let found =
        run_in_holder(holder, args, "rev-list", LOCAL_DEADLINE)?.ok("rev-list", holder.path())?;
    Ok(!found.trim().is_empty())
}

pub(super) fn unheld(holder: RefHolder<'_>, objects: &[String]) -> Result<Vec<String>, Error> {
    if objects.is_empty() {
        return Ok(Vec::new());
    }
    let kinds = are_commits(holder, objects)?;
    let commits: Vec<String> = objects
        .iter()
        .zip(&kinds)
        .filter(|(_, commit)| **commit)
        .map(|(object, _)| object.clone())
        .collect();
    // Most archives hold only commits that origin holds, so one question
    // about many of them answers for all.
    let mut found = Vec::new();
    for some in commits.chunks(MOST_NAMED) {
        if !any_unheld(holder, some)? {
            continue;
        }
        for commit in some {
            if any_unheld(holder, std::slice::from_ref(commit))? {
                found.push(commit.clone());
            }
        }
    }
    // rev-list passes over an object that is no commit without a word, so
    // only a tag of origin that names the object itself holds it.
    let tags = match holder {
        RefHolder::Mirror(_) if commits.len() < objects.len() => refs_under(holder, "refs/tags/")?,
        RefHolder::Mirror(_) | RefHolder::Repository(_) => Vec::new(),
    };
    Ok(objects
        .iter()
        .zip(kinds)
        .filter(|(object, commit)| {
            if *commit {
                found.contains(object)
            } else {
                !tags.iter().any(|(_, held)| held == *object)
            }
        })
        .map(|(object, _)| object.clone())
        .collect())
}

pub(super) fn count_unheld(holder: RefHolder<'_>, commits: &[String]) -> Result<usize, Error> {
    if commits.is_empty() {
        return Ok(0);
    }
    let mut args = vec![OWN_PARENTS, "rev-list", "--count"];
    args.extend(commits.iter().map(String::as_str));
    args.push("--not");
    args.extend(origin(holder));
    args.push("--");
    let printed =
        run_in_holder(holder, args, "rev-list", LOCAL_DEADLINE)?.ok("rev-list", holder.path())?;
    let count = trimmed(&printed);
    count.parse().map_err(|_| Error::CommandFailed {
        operation: "rev-list",
        dir: holder.path().to_path_buf(),
        code: None,
        message: format!("git counted {} commits", in_quotes(&count)),
    })
}
