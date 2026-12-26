//! Whether an ignored directory may be copied to its place in a new checkout.
//!
//! The branch that a checkout starts on decides what stands at that place
//! and which ignore rules apply there. mxv asks before it copies, so a
//! directory that it leaves out never enters the checkout.

use std::fs;
use std::path::{Path, PathBuf};

use crate::backend::Backend;
use crate::error::Error;
use crate::store;
use crate::workspaces::Entry;

/// The name of git's file of ignore rules. git opens it by this name, and a
/// file system that ignores case then finds a `.GITIGNORE` too.
const RULES: &str = ".gitignore";

/// Why mxv leaves a directory out, which the person learns from a warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LeftOut {
    /// A part of its path in the checkout is a symbolic link.
    Link,
    /// A parent of it is a file in the checkout.
    File,
    /// git would offer a file of it to a commit.
    Offered,
    /// The checkout does not ignore the directory itself, and it brings a
    /// `.gitignore` that git would apply to the copy.
    OwnRules,
    /// git gave no answer, as for a place inside a submodule.
    Unknown,
}

impl LeftOut {
    /// Returns the reason as the end of a sentence.
    pub(super) const fn reason(self) -> &'static str {
        match self {
            Self::Link => "a symbolic link stands in its path in the new checkout",
            Self::File => {
                "the new checkout has a file where the repository has its parent directory"
            }
            Self::Offered => {
                "the new checkout does not ignore every file in it, so git could commit one"
            }
            Self::OwnRules => {
                "the new checkout does not ignore the directory itself, and a .gitignore in it could let git commit a file"
            }
            Self::Unknown => {
                "mxv could not find out whether the new checkout ignores it, as for a place inside a submodule"
            }
        }
    }
}

/// What mxv does with a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// Its place is free, and git would offer none of its files.
    Free,
    /// Its parent is missing or something is at its place, as when the
    /// branch tracks the directory. mxv leaves it out without a word.
    Taken,
    /// mxv leaves it out with a warning.
    LeftOut(LeftOut),
}

/// Returns what mxv does with the directory `from`, whose place is `body`,
/// relative to `checkout`.
pub(super) fn place<B: Backend>(backend: &B, from: &Path, checkout: &Path, body: &Path) -> Place {
    let mut at = checkout.to_path_buf();
    let mut parts = body.components().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let last = parts.peek().is_none();
        match Entry::at(&at) {
            Err(_) => return Place::LeftOut(LeftOut::Unknown),
            Ok(Entry::Link) => return Place::LeftOut(LeftOut::Link),
            Ok(Entry::Absent) if last => break,
            Ok(Entry::Absent) => return Place::Taken,
            Ok(Entry::Present) if last => return Place::Taken,
            Ok(Entry::Present) if !at.is_dir() => return Place::LeftOut(LeftOut::File),
            Ok(Entry::Present) => {}
        }
    }
    match refused(backend, from, checkout, body) {
        Ok(None) => Place::Free,
        Ok(Some(reason)) => Place::LeftOut(reason),
        Err(_) => Place::LeftOut(LeftOut::Unknown),
    }
}

/// Returns why git could commit a file of `from` from its place `body` in
/// `checkout`, or `None` when it would offer none.
///
/// git reads nothing below a directory that a rule ignores, so mxv then lists
/// none of its files. Whether a rule ignores the directory itself, and not
/// only what is in it, git tells only for a directory that is there, so mxv
/// makes an empty one for the question and removes it. git shows and commits
/// no empty directory. Otherwise mxv asks about every file.
fn refused<B: Backend>(
    backend: &B,
    from: &Path,
    checkout: &Path,
    body: &Path,
) -> Result<Option<LeftOut>, Error> {
    let to = checkout.join(body);
    let unwritable = |source| Error::Unwritable {
        path: to.clone(),
        source,
    };
    fs::create_dir(&to).map_err(unwritable)?;
    let whole = backend.ignores(checkout, &[body.to_path_buf()]);
    fs::remove_dir(&to).map_err(unwritable)?;
    if whole? {
        return Ok(None);
    }
    let mut files = Vec::new();
    list_files(from, body, &mut files)?;
    if files.iter().any(|file| {
        file.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(RULES))
    }) {
        return Ok(Some(LeftOut::OwnRules));
    }
    Ok((!backend.ignores(checkout, &files)?).then_some(LeftOut::Offered))
}

/// Adds each file and symbolic link below the directory `from` to `files`,
/// as a path below `body`. It follows no link.
fn list_files(from: &Path, body: &Path, files: &mut Vec<PathBuf>) -> Result<(), Error> {
    let unreadable = |source| Error::Inaccessible {
        path: from.to_path_buf(),
        source,
    };
    for entry in store::read_dir(from).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let at = body.join(entry.file_name());
        if entry.file_type().map_err(unreadable)?.is_dir() {
            list_files(&entry.path(), &at, files)?;
        } else {
            files.push(at);
        }
    }
    Ok(())
}
