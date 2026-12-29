use super::{MOST_AT_ONCE, measured};
use crate::failures::MxvFailure;
use crate::sweep::tests::live;
use crate::together::tests::Open;

fn not_found(name: &str) -> MxvFailure {
    MxvFailure::NotFound {
        name: name.to_owned(),
    }
}

#[test]
fn four_workspaces_are_measured_at_once_and_each_row_keeps_its_place() {
    let names = ["a", "gone", "b", "broken", "c", "d", "e"];
    let found = names
        .map(|name| match name {
            "gone" => (name.to_owned(), Err(not_found(name))),
            _ => (name.to_owned(), Ok(live(name))),
        })
        .into_iter()
        .collect();
    let open = Open::default();

    let (keys, entries) = measured(found, |workspace| {
        open.wait_for(MOST_AT_ONCE);
        match workspace.name.as_str() {
            "broken" => Err(not_found("broken")),
            name => Ok(name.to_owned()),
        }
    });

    assert_eq!(open.most(), MOST_AT_ONCE);
    assert_eq!(keys, names);
    let entries: Vec<_> = entries
        .into_iter()
        .map(|entry| entry.map_err(|failure| failure.to_string()))
        .collect();
    let expected = names.map(|name| match name {
        "gone" | "broken" => Err(not_found(name).to_string()),
        _ => Ok(name.to_owned()),
    });
    assert_eq!(entries, expected);
}
