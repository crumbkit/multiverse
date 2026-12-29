use multiverse::Archive;

use super::{MOST_AT_ONCE, expiring, row};
use crate::rows::Expires;
use crate::together::tests::Open;

/// Returns an archive of the workspace `name` in `state`.
fn archive(name: &str, state: &str) -> Archive {
    serde_json::from_value(serde_json::json!({
        "version": 3,
        "id": "0123456789abcdef0123456789abcdef",
        "state": state,
        "time": 0,
        "name": name,
        "kind": "clone",
        "path": format!("/mxv/{name}"),
        "checkouts": [],
    }))
    .unwrap()
}

#[test]
fn eight_archives_are_asked_about_at_once_and_each_row_shows_its_own_answer() {
    // The third archive is not finished, and the last lies behind the page.
    let archives: Vec<Archive> = (0..12)
        .map(|at| {
            let state = if at == 2 { "retiring" } else { "archived" };
            archive(&format!("w{at}"), state)
        })
        .collect();
    let answer = |archive: &Archive| Expires::never(format!("{} stays", archive.name));
    let found = || {
        archives
            .iter()
            .map(|archive| (Some(archive), row(archive)))
            .collect()
    };
    let open = Open::default();

    let rows = expiring(found(), 11, |archive| {
        open.wait_for(MOST_AT_ONCE);
        answer(archive)
    });

    assert_eq!(open.most(), MOST_AT_ONCE);
    let expected: Vec<_> = archives
        .iter()
        .enumerate()
        .map(|(at, archive)| match at {
            2 | 11 => row(archive),
            _ => row(archive).expiring(answer(archive)),
        })
        .map(|row| serde_json::to_value(row).unwrap())
        .collect();
    let rows: Vec<_> = rows
        .into_iter()
        .map(|row| serde_json::to_value(row).unwrap())
        .collect();
    assert_eq!(rows, expected);
}
