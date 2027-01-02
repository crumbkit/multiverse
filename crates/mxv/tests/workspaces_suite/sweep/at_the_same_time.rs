//! Two sweeps that run at the same time fetch in the same clones, and each
//! decides about every workspace as it would alone.

use std::thread;

use super::Setup;

const MERGED: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

#[test]
fn two_sweeps_at_the_same_time_both_find_every_merged_workspace() {
    let setup = Setup::new();
    setup.empty_gh();
    for name in MERGED {
        setup.workspace(name, true, &[]);
    }

    let documents = thread::scope(|scope| {
        let sweeps =
            [(); 2].map(|()| scope.spawn(|| setup.json(&["clean", "merged", "--dry-run"])));
        sweeps.map(|sweep| sweep.join().unwrap())
    });

    for document in documents {
        let found: Vec<(&str, &str)> = document["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap(),
                    row["state"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            found,
            MERGED.map(|name| (name, "would_archive")),
            "{document}"
        );
    }
}
