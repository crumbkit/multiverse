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

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{LOCAL_DEADLINE, MOST_LISTING_BYTES, lines, run_keeping, run_ok, run_with_input};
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
/// names an object that the mirror holds now.
pub(super) fn copy_mirror_refs(checkout: &Path, host: &Host) -> Result<(), Error> {
    let Some(mirror) = shared_mirror(checkout) else {
        return Ok(());
    };
    let held = listed(
        &mirror,
        &["--git-dir=."],
        &["refs/heads/".to_owned(), "refs/tags/".to_owned()],
    )?;
    let origin = host.origin_namespace();
    if share_a_file(held.iter().map(|copy| copy.name.as_str())) {
        copy_by_commit(checkout, &origin, &held)
    } else {
        copy_by_name(checkout, &origin, &mirror)
    }
}

/// A reference and the object that it names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Held {
    /// The object's id.
    object: String,
    /// The whole name of the reference.
    name: String,
}

/// Lists the references of `dir` below `prefixes`, with `options` before the
/// git command.
fn listed(dir: &Path, options: &[&str], prefixes: &[String]) -> Result<Vec<Held>, Error> {
    let mut args: Vec<&str> = options.to_vec();
    args.extend(["for-each-ref", "--format=%(objectname) %(refname)"]);
    args.extend(prefixes.iter().map(String::as_str));
    let printed = run_keeping(
        dir,
        args,
        "for-each-ref",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("for-each-ref", dir)?;
    Ok(lines(&printed)
        .iter()
        .filter_map(|line| {
            let (object, name) = line.split_once(' ')?;
            Some(Held {
                object: object.to_owned(),
                name: name.to_owned(),
            })
        })
        .collect())
}

/// Reports whether two of `names`, up to a `/` or to their ends, differ only in
/// letter case, as `Fix` and `fix`, `Fix` and `fix/a`, or `Feat/a` and
/// `feat/b` do, so that a file system that ignores case could need one file or
/// directory for both. The names tell it on every file system and with every
/// git, which a message of git would not.
fn share_a_file<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen: HashMap<String, &str> = HashMap::new();
    names.into_iter().any(|name| {
        name.match_indices('/')
            .map(|(at, _)| at)
            .chain([name.len()])
            .filter_map(|end| name.get(..end))
            .any(|part| {
                seen.insert(part.to_lowercase(), part)
                    .is_some_and(|other| other != part)
            })
    })
}

/// Copies each reference of `mirror` into the namespace `origin` of
/// `checkout` under its own name, and removes the copies of references that
/// the mirror no longer holds.
fn copy_by_name(checkout: &Path, origin: &str, mirror: &Path) -> Result<(), Error> {
    let heads = format!("+refs/heads/*:{origin}heads/*");
    let tags = format!("+refs/tags/*:{origin}tags/*");
    run_ok(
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
        "fetch from mirror",
        LOCAL_DEADLINE,
    )
    .map(drop)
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
