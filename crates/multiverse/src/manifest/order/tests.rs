use std::path::Path;

use crate::manifest::{Joined, Manifest};
use crate::testing::texts;

const TEXT: &str = "[processes.web]\nargv = [\"true\"]\ndepends_on = [\"db\", \"api\"]\n[processes.api]\nargv = [\"true\"]\ndepends_on = [\"db\"]\n[containers.db]\nimage = \"redis:7\"\n[processes.admin]\nargv = [\"true\"]\n";

fn manifest() -> Manifest {
    Manifest::parse(TEXT, Path::new("/repo/mxv.toml")).unwrap()
}

#[test]
fn an_unknown_unit_is_a_typed_refusal_that_holds_the_name_as_it_was_typed() {
    for typed in ["search", "Web!", "WEB", "", "web ", "a/b"] {
        let unknown = manifest()
            .start_order(&["api".to_owned(), typed.to_owned(), "gone".to_owned()])
            .unwrap_err();
        assert_eq!(unknown.name(), typed);
        assert_eq!(unknown.into_name(), typed);
    }
}

#[test]
fn every_unit_comes_after_its_dependencies_and_otherwise_in_name_order() {
    let manifest = manifest();
    let order = manifest.units_in_order();
    assert_eq!(texts(&order), ["admin", "db", "api", "web"]);
    assert_eq!(manifest.start_order(&[]), Ok(order));
}

#[test]
fn named_units_come_in_the_order_they_were_named_with_their_dependencies_first() {
    let order = manifest()
        .start_order(&["web".to_owned(), "admin".to_owned(), "db".to_owned()])
        .unwrap();
    assert_eq!(texts(&order), ["db", "api", "web", "admin"]);
}

#[test]
fn a_unit_of_another_manifest_that_a_unit_depends_on_is_in_the_order() {
    let joined = Joined {
        units: vec!["api-server".to_owned()],
        ..Joined::default()
    };
    let text = "[processes.proxy]\nargv = [\"true\"]\ndepends_on = [\"api-server\"]\n";
    let manifest = Manifest::parse_joining(text, Path::new("/repo/mxv.toml"), &joined).unwrap();
    assert_eq!(texts(&manifest.units_in_order()), ["api-server", "proxy"]);
}
