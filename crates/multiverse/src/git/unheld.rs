//! Finds the objects that `origin` does not hold, for the expiry of an
//! archive. Every doubt is an error or counts as not held, because the caller
//! deletes an object that `origin` holds.

use std::collections::BTreeSet;

use super::origin_holds::{ids_of, input_of, names};
use super::{run_unswayed, trimmed};
use crate::backend::RefHolder;
use crate::error::Error;
use crate::printable::in_quotes;

/// The most objects that one command line names.
const MOST_NAMED: usize = 500;

/// The option that makes git read each commit's own parents, so a
/// replacement reference of a person's repository joins no commit to a branch
/// of `origin`.
const OWN_PARENTS: &str = "--no-replace-objects";

/// What the repository of a holder shows of `origin`.
enum Shown {
    /// The ids of the objects that the heads and tags of a mirror name.
    Mirror {
        /// The ids for both kinds.
        all: BTreeSet<String>,
        /// The ids for the tags alone.
        tags: BTreeSet<String>,
    },
    /// The remote branches of `origin` in another repository, which git reads.
    Remotes,
}

impl Shown {
    /// Reads what `holder` shows of `origin`.
    ///
    /// # Errors
    ///
    /// Returns the failure to read the names of a mirror, as [`names`] says.
    fn by(holder: RefHolder<'_>) -> Result<Self, Error> {
        let RefHolder::Mirror(mirror) = holder else {
            return Ok(Self::Remotes);
        };
        let held = names(mirror)?;
        let tags = held
            .iter()
            .filter(|held| held.name.starts_with("refs/tags/"));
        Ok(Self::Mirror {
            tags: ids_of(tags.cloned().collect()),
            all: ids_of(held),
        })
    }

    /// Reports whether a tag of `origin` names `object` itself. Only a mirror
    /// shows the tags of `origin`.
    fn has_tag_of(&self, object: &str) -> bool {
        matches!(self, Self::Mirror { tags, .. } if tags.contains(object))
    }

    /// Returns what `rev-list` with `option` prints about the commits that
    /// `commits` reach in `holder` and that nothing of `origin` reaches.
    fn beyond(
        &self,
        holder: RefHolder<'_>,
        option: &str,
        commits: &[String],
    ) -> Result<String, Error> {
        let mut args = vec![OWN_PARENTS, "rev-list", option];
        args.extend(commits.iter().map(String::as_str));
        let input = match self {
            Self::Mirror { all, .. } => {
                args.push("--stdin");
                Some(input_of(all, "^"))
            }
            Self::Remotes => {
                args.extend(["--not", "--remotes=origin"]);
                None
            }
        };
        args.push("--");
        run_unswayed(holder, args, input, "rev-list")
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
    let args = [
        OWN_PARENTS,
        "cat-file",
        "--batch-check=%(objectname) %(objecttype)",
    ];
    let mut input = objects.join("\n");
    input.push('\n');
    let listed = run_unswayed(holder, args, Some(input.into_bytes()), "cat-file")?;
    let mut described = listed.lines();
    objects
        .iter()
        .map(|object| {
            let kind = described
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
    let origin = Shown::by(holder)?;
    let any_unheld = |commits: &[String]| {
        let found = origin.beyond(holder, "--max-count=1", commits)?;
        Ok::<_, Error>(!found.trim().is_empty())
    };
    // Most archives hold only commits that origin holds, so one question
    // about many of them answers for all.
    let mut found = Vec::new();
    for some in commits.chunks(MOST_NAMED) {
        if !any_unheld(some)? {
            continue;
        }
        for commit in some {
            if any_unheld(std::slice::from_ref(commit))? {
                found.push(commit.clone());
            }
        }
    }
    // rev-list passes over an object that is no commit without a word, so
    // only a tag of origin that names the object itself holds it.
    Ok(objects
        .iter()
        .zip(kinds)
        .filter(|(object, commit)| {
            if *commit {
                found.contains(object)
            } else {
                !origin.has_tag_of(object)
            }
        })
        .map(|(object, _)| object.clone())
        .collect())
}

pub(super) fn count_unheld(holder: RefHolder<'_>, commits: &[String]) -> Result<usize, Error> {
    if commits.is_empty() {
        return Ok(0);
    }
    let printed = Shown::by(holder)?.beyond(holder, "--count", commits)?;
    let count = trimmed(&printed);
    count.parse().map_err(|_| Error::CommandFailed {
        operation: "rev-list",
        dir: holder.path().to_path_buf(),
        code: None,
        message: format!("git counted {} commits", in_quotes(&count)),
    })
}
