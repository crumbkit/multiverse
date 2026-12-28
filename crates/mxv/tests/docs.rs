//! The tests that hold `README.md` to the failure codes that mxv defines, and
//! `LIFECYCLE.md` to the tests that the sources declare.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

/// Returns the rows of the first table after the heading `heading` in
/// `text`, one string for each row below the separator, or `None` when
/// `text` has no such heading.
fn table_after<'a>(text: &'a str, heading: &str) -> Option<Vec<&'a str>> {
    let start = text.lines().position(|line| line == heading)?;
    let rows = text
        .lines()
        .skip(start + 1)
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .collect();
    Some(rows)
}

#[test]
fn the_restore_table_has_a_row_for_every_restore_code() {
    let readme = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"))
        .expect("README.md can be read");
    let rows =
        table_after(&readme, "### Restoring").expect("README.md has the heading ### Restoring");
    let missing: Vec<&str> = mxv::CODES
        .iter()
        .chain(mxv::ARCHIVE_CODES)
        .map(|code| code.as_str())
        .filter(|code| code.starts_with("mxv::restore::"))
        .filter(|code| {
            let cell = format!("| `{code}` |");
            !rows.iter().any(|row| row.starts_with(&cell))
        })
        .collect();
    assert!(
        missing.is_empty(),
        "the table under ### Restoring in crates/mxv/README.md has no row for {missing:?}"
    );
}

/// The fewest words of a name that `LIFECYCLE.md` holds between backticks and
/// that the check below reads as a test's. A test is named as a sentence, and
/// the longest other name in the file, `agrees_at_every_stop`, has four words.
const TEST_WORDS: usize = 5;

/// Returns each name between backticks in `text` that has the form of a
/// test's name, with the number of its line.
fn named_tests(text: &str) -> Vec<(usize, &str)> {
    let is_test = |name: &&str| {
        name.split('_').count() >= TEST_WORDS
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    };
    text.lines()
        .enumerate()
        .flat_map(|(index, line)| {
            let names = line.split('`').skip(1).step_by(2).filter(is_test);
            names.map(move |name| (index + 1, name))
        })
        .collect()
}

/// Adds the name of each function below a `#[test]` line in the Rust files
/// under `dir` to `declared`.
fn add_declared_tests(dir: &Path, declared: &mut BTreeSet<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            add_declared_tests(&path, declared)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path)?;
            let mut below = false;
            for line in source.lines().map(str::trim_start) {
                if line == "#[test]" {
                    below = true;
                } else if below && let Some(rest) = line.strip_prefix("fn ") {
                    declared.extend(rest.split('(').next().map(str::to_owned));
                    below = false;
                }
            }
        }
    }
    Ok(())
}

#[test]
fn every_test_that_lifecycle_names_is_declared_in_a_source() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crate has a parent directory");
    let lifecycle =
        fs::read_to_string(crates.join("../LIFECYCLE.md")).expect("LIFECYCLE.md can be read");
    let mut declared = BTreeSet::new();
    add_declared_tests(crates, &mut declared).expect("the sources can be read");
    let named = named_tests(&lifecycle);
    assert!(!named.is_empty(), "LIFECYCLE.md names no test");
    let missing: Vec<(usize, &str)> = named
        .into_iter()
        .filter(|(_, name)| !declared.contains(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "LIFECYCLE.md names tests that no source under crates/ declares, each with its line: {missing:#?}"
    );
}
