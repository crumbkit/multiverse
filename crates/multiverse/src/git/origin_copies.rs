//! A clone's private copies of its mirror's heads and tags, which let the
//! count of unpushed commits treat them as pushed.
//!
//! The copies lie in the origin namespace of a host, such as
//! `refs/mxv/origin/`, and only their commits matter. mxv copies each
//! reference under its own name with one `git fetch` from the mirror. When
//! the mirror holds two names of which a part differs only in letter case,
//! such as `Fix` and `fix`, or `Fix` and `fix/a`, a file system that ignores
//! case would need one place for both copies, so mxv then names each copy
//! after its commit. It changes no reference outside the namespace.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::contact::moved_a_reference;
use super::shared_names::{Held, delete_each, gone_beside_another, listed, share_a_file};
use super::{LOCAL_DEADLINE, run, run_with_input};
use crate::backend::RefHolder;
use crate::error::Error;
use crate::host::Host;
use crate::store;

#[cfg(test)]
mod tests;

/// Returns the mirror that `checkout` shares objects with, read from its
/// alternates file, or `None` when it shares none.
fn shared_mirror(checkout: &Path) -> Option<PathBuf> {
    let objects = checkout.join(".git").join("objects");
    let alternates = store::read_to_string(objects.join("info").join("alternates")).ok()?;
    alternates
        .lines()
        .map(|line| objects.join(line))
        .find_map(|path| path.parent().map(Path::to_path_buf))
}

/// Copies the heads and tags that the mirror of `checkout` holds into the
/// checkout's origin namespace of `host`, so that the count of unpushed
/// commits treats them as pushed. The mirror holds origin's heads and tags as
/// of its last fetch, and the copy contacts no remote. Afterwards every copy
/// names an object that the mirror held when mxv last read its names. When git
/// copied them under their own names, mxv reads them again after that.
pub(super) fn copy_mirror_refs(checkout: &Path, host: &Host) -> Result<(), Error> {
    let Some(mirror) = shared_mirror(checkout) else {
        return Ok(());
    };
    let read = || {
        listed(
            &mirror,
            &["--git-dir=."],
            &["refs/heads/".to_owned(), "refs/tags/".to_owned()],
        )
    };
    let share = |held: &[Held]| share_a_file(held.iter().map(|copy| copy.name.as_str()));
    let origin = host.origin_namespace();
    let before = read()?;
    if share(&before) {
        return copy_by_commit(checkout, &origin, &before);
    }
    let copied = copy_by_name(checkout, &origin, &mirror);
    if copied.is_err() {
        if !delete_gone_copies(checkout, &origin, &before)? {
            return copied;
        }
        copy_by_name(checkout, &origin, &mirror)?;
    }
    // Another mxv command can fetch the mirror while git copies.
    let now = read()?;
    if share(&now) || !are_right(checkout, &origin, &now)? {
        copy_by_commit(checkout, &origin, &now)?;
    }
    Ok(())
}

/// Reports whether each copy in the namespace `origin` of `checkout` is right,
/// as [`copy_by_commit`] describes, where the mirror holds `held`.
fn are_right(checkout: &Path, origin: &str, held: &[Held]) -> Result<bool, Error> {
    let present = listed(checkout, &[], &[origin.to_owned(), "refs/tags/".to_owned()])?;
    let (copies, own): (Vec<Held>, Vec<Held>) = present
        .into_iter()
        .partition(|copy| copy.name.starts_with(origin));
    let same: HashSet<&Held> = held.iter().collect();
    let objects: HashSet<&str> = held.iter().map(|copy| copy.object.as_str()).collect();
    Ok(copies.iter().all(|copy| {
        let source = Held {
            object: copy.object.clone(),
            name: copy.name.replacen(origin, "refs/", 1),
        };
        // Nearly every copy is one of these, and a repository can have
        // thousands of tags.
        same.contains(&source)
            || objects.contains(copy.object.as_str()) && !hides_a_tag(copy, origin, &own, held)
    }))
}

/// Deletes from the namespace `origin` of `checkout` the copies that
/// [`gone_beside_another`] names, where the mirror holds `held`, and reports
/// whether it deleted all of them and there was one. Someone can have packed
/// two copies whose names differ only in letter case, and git cannot remove
/// both in one fetch.
fn delete_gone_copies(checkout: &Path, origin: &str, held: &[Held]) -> Result<bool, Error> {
    let kept: HashSet<String> = held
        .iter()
        .filter_map(|held| held.name.strip_prefix("refs/"))
        .map(|name| format!("{origin}{name}"))
        .collect();
    let present = listed(checkout, &[], &[origin.to_owned()])?;
    let gone = gone_beside_another(&present, &kept);
    Ok(!gone.is_empty() && delete_each(RefHolder::Repository(checkout), &gone).is_ok())
}

/// Copies each reference of `mirror` into the namespace `origin` of
/// `checkout` under its own name, and removes the copies of references that
/// the mirror no longer holds.
///
/// Another mxv command can copy into the same clone at the same time, and git
/// then refuses to move a reference that the other copy has moved. Only for
/// that answer the copy runs once more, and git then reads the mirror again.
/// The caller reads the names of the mirror after a copy that succeeds.
fn copy_by_name(checkout: &Path, origin: &str, mirror: &Path) -> Result<(), Error> {
    let heads = format!("+refs/heads/*:{origin}heads/*");
    let tags = format!("+refs/tags/*:{origin}tags/*");
    let operation = "fetch from mirror";
    let copy = || {
        run(
            checkout,
            [
                OsStr::new("fetch"),
                OsStr::new("--quiet"),
                OsStr::new("--no-tags"),
                OsStr::new("--prune"),
                OsStr::new("--no-auto-gc"),
                OsStr::new("--no-write-fetch-head"),
                OsStr::new("--no-recurse-submodules"),
                mirror.as_os_str(),
                OsStr::new(&heads),
                OsStr::new(&tags),
            ],
            operation,
            LOCAL_DEADLINE,
        )
    };
    let mut copied = copy()?;
    if moved_a_reference(&copied) {
        copied = copy()?;
    }
    copied.ok(operation, checkout).map(drop)
}

/// Gives the namespace `origin` of `checkout` a copy named after each object
/// of `held`, and then puts right every other copy there that is wrong: one
/// that names an object which the mirror no longer holds, and one that
/// [`hides_a_tag`]. So no copy lets a commit or a tag pass that origin gave
/// up. The clone borrows the mirror's objects, so nothing is fetched.
///
/// A wrong copy is pointed at an object of `held`, and is deleted only when
/// that has no effect, because git needs the lock of `packed-refs` for a
/// deletion alone, and a killed git can have left it. A later
/// [`copy_by_name`] removes the copies that this one named.
fn copy_by_commit(checkout: &Path, origin: &str, held: &[Held]) -> Result<(), Error> {
    let objects: BTreeSet<&str> = held.iter().map(|copy| copy.object.as_str()).collect();
    let namespace = [origin.to_owned()];
    let present = listed(checkout, &[], &namespace)?;
    let created: Vec<String> = objects
        .iter()
        .map(|object| (object, format!("{origin}heads/{object}")))
        .filter(|(object, name)| {
            !present
                .iter()
                .any(|copy| copy.name == *name && copy.object == **object)
        })
        .map(|(object, name)| format!("update {name} {object}"))
        .collect();
    update(checkout, &created)?;
    let own = listed(checkout, &[], &["refs/tags/".to_owned()])?;
    let wrong = |copy: &Held| {
        !objects.contains(copy.object.as_str()) || hides_a_tag(copy, origin, &own, held)
    };
    for delete in [false, true] {
        let mut before: Option<Vec<Held>> = None;
        loop {
            let mut stale = listed(checkout, &[], &namespace)?;
            stale.retain(wrong);
            if stale.is_empty() {
                return Ok(());
            }
            // A deletion can uncover a packed copy that shared the file of the
            // deleted one, so there only the same list again is no progress.
            let stuck = before.is_some_and(|before| {
                if delete {
                    before == stale
                } else {
                    stale.len() >= before.len()
                }
            });
            if stuck {
                break;
            }
            before = Some(stale.clone());
            // One transaction cannot lock two names that share a file, so
            // each round takes one of them.
            let mut seen = HashSet::new();
            stale.retain(|copy| seen.insert(copy.name.to_lowercase()));
            let changes: Vec<String> = stale
                .iter()
                .map(|copy| {
                    let right = objects.iter().find(|object| {
                        let pointed = Held {
                            object: (**object).to_owned(),
                            name: copy.name.clone(),
                        };
                        !delete && !wrong(&pointed)
                    });
                    match right {
                        Some(object) => format!("update {} {object}", copy.name),
                        None => format!("delete {}", copy.name),
                    }
                })
                .collect();
            update(checkout, &changes)?;
        }
    }
    Err(Error::CommandFailed {
        operation: "update-ref",
        dir: checkout.to_path_buf(),
        code: None,
        message: "a copy of origin's references in the clone stays out of date".to_owned(),
    })
}

/// Reports whether `copy`, below the namespace `origin`, is a copy of a tag
/// that the mirror, which holds `held`, does not have, while one of `own`, the
/// clone's own tags, has its name and its object. An archive leaves out an own
/// tag that such a copy shows as origin's, so its name would be lost.
fn hides_a_tag(copy: &Held, origin: &str, own: &[Held], held: &[Held]) -> bool {
    copy.name
        .strip_prefix(origin)
        .filter(|name| name.starts_with("tags/"))
        .is_some_and(|name| {
            let tag = Held {
                object: copy.object.clone(),
                name: format!("refs/{name}"),
            };
            own.contains(&tag) && !held.contains(&tag)
        })
}

/// Makes `changes`, each one a line of `git update-ref --stdin`, in
/// `checkout`, all of them or none.
fn update(checkout: &Path, changes: &[String]) -> Result<(), Error> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut input = changes.join("\n");
    input.push('\n');
    run_with_input(
        checkout,
        ["update-ref", "--no-deref", "--stdin"],
        input.into_bytes(),
        "update-ref",
        LOCAL_DEADLINE,
    )?
    .ok("update-ref", checkout)
    .map(drop)
}
