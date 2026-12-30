use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::Path;

use rustix::io::Errno;

use super::{Walk, walk};
use crate::error::Error;
use crate::store;
use crate::testing::write;

/// Walks a directory that holds `src/notes.md`, where opening `src` fails
/// with `errno`.
fn walked(errno: Errno) -> (Result<(), Error>, Walk) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("src");
    std::fs::create_dir(&source).unwrap();
    write(source.join("notes.md"), "text");
    let mut totals = Walk::default();
    let result = walk(
        dir.path(),
        &BTreeMap::new(),
        &HashSet::new(),
        &mut totals,
        |path: &Path| {
            if path == source {
                Err(io::Error::from_raw_os_error(errno.raw_os_error()))
            } else {
                store::read_dir(path)
            }
        },
    );
    (result, totals)
}

#[test]
fn a_walk_that_runs_out_of_open_files_fails_and_names_the_directory() {
    for errno in [Errno::MFILE, Errno::NFILE] {
        let (result, _) = walked(errno);
        let Err(Error::Inaccessible { path, source }) = result else {
            panic!("{errno:?} gave {result:?}");
        };
        assert!(path.ends_with("src"), "{}", path.display());
        assert_eq!(source.raw_os_error(), Some(errno.raw_os_error()));
    }
}

#[test]
fn a_walk_leaves_out_a_directory_that_was_deleted_meanwhile() {
    let (result, totals) = walked(Errno::NOENT);
    result.unwrap();
    assert!(totals.modified.is_some());
}
