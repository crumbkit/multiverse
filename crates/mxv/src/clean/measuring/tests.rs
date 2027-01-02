use super::{at_once_under, measured};
use crate::failures::MxvFailure;
use crate::together::tests::Open;

fn live(name: &str) -> multiverse::Workspace {
    serde_json::from_value(serde_json::json!({
        "version": 4,
        "id": "0123456789abcdef0123456789abcdef",
        "name": name,
        "kind": "clone",
        "path": format!("/mxv/{name}"),
        "state": "live",
        "checkouts": [],
    }))
    .unwrap()
}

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

    let (keys, entries) = measured(found, 4, |workspace| {
        open.wait_for(4);
        match workspace.name.as_str() {
            "broken" => Err(not_found("broken")),
            name => Ok(name.to_owned()),
        }
    });

    assert_eq!(open.most(), 4);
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

#[test]
fn the_limit_of_open_files_decides_how_many_measurements_run_at_once() {
    let expected = [
        (Some(0), 1),
        (Some(64), 1),
        (Some(255), 1),
        (Some(256), 2),
        (Some(455), 3),
        (Some(456), 4),
        (Some(1_048_576), 4),
        (None, 4),
    ];
    for (limit, most) in expected {
        assert_eq!(at_once_under(limit), most, "{limit:?}");
    }
}
