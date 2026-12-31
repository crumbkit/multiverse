//! What a restore does not bring back as it was, although nothing in the way of
//! an archive names it: the names that only a clone holds, and the files whose
//! bytes or permissions git changes when it writes them again.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::archive::Archives;
use crate::backend::{Backend, LocalNames, Rewritten};
use crate::error::Error;
use crate::overlap::both;
use crate::printable::{each_in_quotes, in_quotes};
use crate::store;
use crate::workspaces::{CheckoutRemoval, Workspaces, delete_directory};

/// The most files that one warning names. It counts the others.
const MOST_NAMED: usize = 20;

/// What a restore of one checkout would not bring back as it was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotRestored {
    /// Whether the checkout is a worktree.
    worktree: bool,
    /// What only the clone holds. A worktree shares all of it with its
    /// repository, except a configuration of its own.
    names: LocalNames,
    /// The files that git converts or filters, or `None` when mxv could not
    /// compare them.
    rewritten: Option<Rewritten>,
    /// Each uncommitted file with stricter permissions than a restore gives it.
    stricter: Vec<String>,
}

/// A private directory below the archives' data, deleted when it drops. One
/// that a killed run leaves is a leftover that `mxv repair --orphans` lists.
struct Scratch(PathBuf);

impl Scratch {
    /// Returns a directory that no other run has. Nothing creates it yet.
    fn of(archives: &Archives) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let count = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(archives.scratch(&format!("comparing-{}-{count}", std::process::id())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // What stays is a leftover, and the comparison is done.
        let _ = delete_directory(&self.0);
    }
}

/// Returns the first [`MOST_NAMED`] of `files`, or of other items, in quotation
/// marks, and how many more there are.
pub(crate) fn named(files: &[String]) -> String {
    let quoted: Vec<String> = files.iter().map(in_quotes).collect();
    first_few(&quoted)
}

/// Returns the first [`MOST_NAMED`] of `items` as they are, and how many more
/// there are.
pub(crate) fn first_few(items: &[String]) -> String {
    let shown: Vec<&str> = items.iter().take(MOST_NAMED).map(String::as_str).collect();
    let shown = shown.join(", ");
    match items.len().saturating_sub(MOST_NAMED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Returns the warning that the linked worktree `worktree` stops working when
/// mxv deletes the clone `clone`, which is in quotation marks.
pub(crate) fn stops_working(worktree: &str, clone: &str) -> String {
    format!(
        "the worktree {} was made from the clone {clone}, and it stops working when mxv deletes the clone",
        in_quotes(worktree)
    )
}

impl NotRestored {
    /// Returns one warning for each kind of thing in the checkout `folder`
    /// that a restore does not bring back as it was.
    pub(super) fn warnings(&self, folder: &str) -> Vec<String> {
        let folder = in_quotes(folder);
        let names = &self.names;
        let kind = if self.worktree { "worktree" } else { "clone" };
        let mut warnings: Vec<String> = [
            ("remotes", &names.remotes),
            ("hooks", &names.hooks),
            ("configuration keys", &names.config),
            ("exclude rules", &names.excludes),
            ("attribute rules", &names.attributes),
        ]
        .into_iter()
        .filter(|(_, listed)| !listed.is_empty())
        .map(|(what, listed)| {
            format!(
                "the restored {kind} {folder} will not have the {what} {}, which exist only in this {kind}",
                each_in_quotes(listed, ", ")
            )
        })
        .collect();
        let linked = names.worktrees.iter();
        warnings.extend(linked.map(|worktree| stops_working(worktree, &folder)));
        if names.lfs_objects {
            warnings.push(format!(
                "the clone {folder} holds contents of Git LFS, and those that were never pushed are deleted with it"
            ));
        }
        if names.hides_upstream {
            warnings.push(format!(
                "the branch of the restored clone {folder} will have no upstream, because the address that it tracks holds a user name or a password"
            ));
        }
        match &self.rewritten {
            None => warnings.push(format!(
                "mxv could not compare the files of {folder} with what a restore writes, so a restore may change some of them"
            )),
            Some(rewritten) => {
                if !rewritten.converted.is_empty() {
                    warnings.push(format!(
                        "a restore of {folder} writes other bytes in {}, because git converts the line endings, the $Id$ text or the encoding of each",
                        named(&rewritten.converted)
                    ));
                }
                if !rewritten.filtered.is_empty() {
                    warnings.push(format!(
                        "a restore of {folder} may write other bytes in {}, because a filter of the git configuration applies to each",
                        named(&rewritten.filtered)
                    ));
                }
            }
        }
        let late = self
            .rewritten
            .iter()
            .flat_map(|found| &found.late_attributes);
        let late: Vec<String> = late.cloned().collect();
        if !late.is_empty() {
            warnings.push(format!(
                "a restore of {folder} writes {}, which git ignores, after the uncommitted files, so its rules do not apply to them then",
                named(&late)
            ));
        }
        if !self.stricter.is_empty() {
            warnings.push(format!(
                "a restore of {folder} gives {} the permissions of a new file, which are wider than those of each now",
                named(&self.stricter)
            ));
        }
        warnings
    }

    /// Returns one sentence for each kind of thing that `later` holds and this
    /// one, which the plan of the archive read, does not.
    pub(crate) fn gained(&self, later: &Self) -> Vec<String> {
        let mut found = Vec::new();
        let (names, new) = (&self.names, &later.names);
        for (what, before, after) in [
            ("remote", &names.remotes, &new.remotes),
            ("hook", &names.hooks, &new.hooks),
            ("configuration key", &names.config, &new.config),
            ("exclude rule", &names.excludes, &new.excludes),
            ("attribute rule", &names.attributes, &new.attributes),
            ("linked worktree", &names.worktrees, &new.worktrees),
        ] {
            found.extend(gains(what, before, after));
        }
        if new.lfs_objects && !names.lfs_objects {
            found.push("new contents of Git LFS".to_owned());
        }
        if new.hides_upstream && !names.hides_upstream {
            found.push("the branch tracks another address".to_owned());
        }
        if found.is_empty() && names.digest != new.digest {
            found.push(
                "a value of the clone's configuration, or one of its hooks, changed".to_owned(),
            );
        }
        match (&self.rewritten, &later.rewritten) {
            (Some(before), Some(after)) => {
                found.extend(gains(
                    "file that git converts",
                    &before.converted,
                    &after.converted,
                ));
                found.extend(gains(
                    "file with a filter",
                    &before.filtered,
                    &after.filtered,
                ));
                found.extend(gains(
                    "ignored .gitattributes",
                    &before.late_attributes,
                    &after.late_attributes,
                ));
            }
            (Some(_), None) => found.push(
                "mxv could not compare the files again with what a restore writes".to_owned(),
            ),
            (None, _) => {}
        }
        found.extend(gains(
            "file with stricter permissions",
            &self.stricter,
            &later.stricter,
        ));
        found
    }
}

/// Returns one sentence for each item of `after` that `before` lacks.
fn gains(what: &str, before: &[String], after: &[String]) -> Vec<String> {
    let before: BTreeSet<&String> = before.iter().collect();
    let new = after.iter().filter(|item| !before.contains(item));
    new.map(|item| format!("new {what}: {}", in_quotes(item)))
        .collect()
}

/// Returns each regular file of `paths` below `dir` whose permissions lack a
/// bit that a new file gets in `scratch`, as git gives an executable file and
/// any other one when it writes them.
fn stricter(dir: &Path, paths: &[String], scratch: &Path) -> Result<Vec<String>, Error> {
    let modes: Vec<(&String, u32)> = paths
        .iter()
        .filter_map(|path| {
            let metadata = fs::symlink_metadata(dir.join(path)).ok()?;
            metadata
                .is_file()
                .then(|| (path, metadata.permissions().mode()))
        })
        .collect();
    if modes.is_empty() {
        return Ok(Vec::new());
    }
    let (plain, executable) = store::new_file_modes(scratch)?;
    Ok(modes
        .into_iter()
        .filter(|(_, mode)| {
            // git keeps the owner's execute bit alone.
            let given = if mode & 0o100 == 0 { plain } else { executable };
            given & !mode != 0
        })
        .map(|(path, _)| path.clone())
        .collect())
}

impl<B: Backend> Workspaces<B> {
    /// Returns what a restore of the checkout that `planned` retires, which is
    /// at `dir` now, would not bring back as it was. `left_out` holds the files
    /// whose uncommitted content the archive loses with `force`.
    pub(in crate::archive) fn not_restored(
        &self,
        archives: &Archives,
        planned: &CheckoutRemoval,
        dir: &Path,
        left_out: &[String],
    ) -> Result<NotRestored, Error> {
        let checkout = &planned.checkout;
        let worktree = checkout.made.is_worktree();
        let scratch = Scratch::of(archives);
        // The comparison writes below `scratch` alone, so neither read sees
        // the other.
        let (names, rewritten) = both(
            || {
                if worktree {
                    self.backend.worktree_names(dir)
                } else {
                    self.backend.local_names(dir, checkout.working_source())
                }
            },
            || self.backend.rewritten(dir, left_out, &scratch.0),
        );
        let names = names?;
        // A comparison that fails is a warning, so it refuses no archive.
        let compared = rewritten.and_then(|rewritten| {
            let stricter = stricter(dir, &rewritten.uncommitted, &scratch.0)?;
            Ok((rewritten, stricter))
        });
        let (rewritten, stricter) = match compared {
            Ok((rewritten, stricter)) => (Some(rewritten), stricter),
            Err(_) => (None, Vec::new()),
        };
        Ok(NotRestored {
            worktree,
            names,
            rewritten,
            stricter,
        })
    }
}
