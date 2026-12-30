//! Archives of a file that was edited in the second in which git recorded it,
//! so that its size and times look unchanged.
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::os::unix::fs::MetadataExt as _;
use std::thread;
use std::time::Duration;

use super::*;
use crate::backend::FindsRewritten as _;

/// Writes `recorded` to `a.txt`, has git record it with `record`, writes
/// `edited`, which is as long, and repeats this with fresh text until all of
/// it happened in one second. Each text is one line that ends with `ending`.
/// It returns once that second is over, so a copy of the index made afterwards
/// has a later time.
fn edited_in_the_second_of(checkout: &Path, ending: &str, record: &dyn Fn()) -> (String, String) {
    for attempt in 100..200 {
        let (recorded, edited) = (
            format!("recorded {attempt}{ending}"),
            format!("edited-- {attempt}{ending}"),
        );
        assert_eq!(recorded.len(), edited.len());
        write(checkout.join("a.txt"), &recorded);
        let before = fs::metadata(checkout.join("a.txt")).unwrap();
        record();
        write(checkout.join("a.txt"), &edited);
        let after = fs::metadata(checkout.join("a.txt")).unwrap();
        if (before.mtime(), before.ctime()) == (after.mtime(), after.ctime()) {
            thread::sleep(Duration::from_millis(1100));
            return (recorded, edited);
        }
    }
    panic!("git was too slow here: no record and edit fell in one second");
}

fn keeps_an_edit_made_right_after(kind: Kind, stage_only: bool) {
    let setup = setup(kind);
    setup.create();
    let checkout = setup.checkout();
    let (recorded, edited) = edited_in_the_second_of(&checkout, "\n", &|| {
        git(&checkout, &["add", "a.txt"]);
        if !stage_only {
            git(&checkout, &["commit", "--quiet", "-m", "Record a.txt"]);
        }
    });
    setup.archive();
    assert!(!checkout.exists());
    setup.restore();
    assert_eq!(fs::read_to_string(checkout.join("a.txt")).unwrap(), edited);
    assert_eq!(git(&checkout, &["show", ":a.txt"]), recorded);
}

#[test]
fn an_edit_in_the_second_of_its_git_add_comes_back_with_the_archive() {
    keeps_an_edit_made_right_after(Kind::Worktree, true);
    keeps_an_edit_made_right_after(Kind::Clone, true);
}

#[test]
fn an_edit_in_the_second_of_its_commit_comes_back_with_the_archive() {
    keeps_an_edit_made_right_after(Kind::Worktree, false);
    keeps_an_edit_made_right_after(Kind::Clone, false);
}

#[test]
fn an_edit_in_the_second_of_its_git_add_is_compared_with_its_own_text() {
    let setup = setup(Kind::Clone);
    setup.create();
    let checkout = setup.checkout();
    write(checkout.join(".gitattributes"), "*.txt text eol=crlf\n");
    edited_in_the_second_of(&checkout, "\r\n", &|| {
        git(&checkout, &["add", "a.txt"]);
    });
    let scratch = setup.base.join("scratch");
    let found = Git
        .rewritten(&checkout, &["a.txt".to_owned()], &scratch)
        .unwrap();
    assert!(scratch.exists(), "nothing was compared");
    assert_eq!(found.converted, [""; 0]);
}
