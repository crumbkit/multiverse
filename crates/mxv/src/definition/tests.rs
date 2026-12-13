use multiverse::{Manifest, ServiceKind};

use super::Read;
use super::build::{build, kind_spelling};
use super::document::NeedEntry;

#[test]
fn every_built_in_kind_prints_as_mxv_its_name_and_major_version_1() {
    for kind in ServiceKind::ALL {
        let manifest = Manifest::parse(
            &format!("version = 1\n[service.one]\nkind = \"{}\"\n", kind.as_str()),
            std::path::Path::new("mxv.toml"),
        )
        .unwrap();
        let read = Read {
            manifest: Some(manifest),
            ..Read::default()
        };
        let definition = build(
            "github.com/acme/app",
            &read,
            &[],
            super::document::Mode::Production,
            None,
        )
        .unwrap();
        let [NeedEntry::Service(service)] = definition.needs.as_slice() else {
            panic!("{:?}", definition.needs);
        };
        assert_eq!(service.kind, format!("mxv/{}@1", kind.as_str()));
        assert_eq!(service.kind, kind_spelling(kind));
        assert_eq!(
            definition.kinds_used.first().map(|used| used.kind.clone()),
            Some(format!("mxv/{}", kind.as_str()))
        );
    }
}

#[test]
fn a_table_pads_each_column_but_the_last_to_its_widest_cell_with_two_spaces_between() {
    let lines = super::text::table(
        &["name", "needs"],
        vec![
            vec!["test".to_owned(), "db, fixtures".to_owned()],
            vec!["lint-all".to_owned(), "-".to_owned()],
        ],
    );
    assert_eq!(
        lines,
        [
            "  name      needs",
            "  test      db, fixtures",
            "  lint-all  -"
        ]
    );
    assert!(super::text::table(&["name"], Vec::new()).is_empty());
}
