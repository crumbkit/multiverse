use phase::{Selection, Target};

use super::{apps, selection};

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_selection_holds_every_unit_it_is_given_and_an_empty_one_is_every_unit() {
    let units = apps(names(&["mxv-postgres", "web"]).iter()).unwrap();
    let target = |app: &str| Target {
        app: app.parse().unwrap(),
        process: None,
    };
    assert_eq!(
        selection(&units),
        Selection::only(vec![target("mxv-postgres"), target("web")])
    );
    assert_eq!(selection(&[]), Selection::All);
}

#[test]
fn a_name_that_is_no_apps_is_returned_and_never_left_out() {
    assert_eq!(
        apps(names(&["web", "Web!", "x y"]).iter()),
        Err("Web!".to_owned())
    );
}
