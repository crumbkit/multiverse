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

#[test]
fn the_note_of_a_definition_repeats_what_the_caller_gave_beside_json() {
    use clap::Parser as _;

    use crate::cli::{Cli, Verb};

    for (given, printed) in [
        (&[][..], ""),
        (&["--repo", "a b"], " --repo 'a b'"),
        (&["--repo=-n"], " --repo=-n"),
        (
            &["--unit", "web,api", "--mode", "local"],
            " --unit web,api --mode local",
        ),
        (&["--mode", "production"], ""),
    ] {
        let line = ["mxv", "definition"].iter().chain(given);
        let Verb::Definition(args) = Cli::try_parse_from(line).unwrap().verb else {
            panic!("{given:?}");
        };
        let note = super::note(&args);
        assert_eq!(
            note,
            format!(
                "`mxv definition{printed} --json` prints every field, and `mxv schemas show mxv/definition/v1` prints the schema."
            )
        );
        // The check knows the flag with its value in a word of its own.
        crate::question::results_tests::check_text(&note.replace("--repo=-n", "--repo n"));
    }
}

#[test]
fn the_note_of_a_definition_puts_a_placeholder_for_a_directory_that_cannot_print() {
    use clap::Parser as _;

    use crate::cli::{Cli, Verb};

    for repo in ["a`b", "a\nb", "-a`b"] {
        let repo = format!("--repo={repo}");
        let line = [
            "mxv",
            "definition",
            &repo,
            "--unit",
            "web,api",
            "--mode",
            "local",
        ];
        let Verb::Definition(args) = Cli::try_parse_from(line).unwrap().verb else {
            panic!("{repo:?}");
        };
        let note = super::note(&args);
        assert_eq!(
            note,
            "`mxv definition --repo <DIR> --unit web,api --mode local --json` prints every field, and `mxv schemas show mxv/definition/v1` prints the schema."
        );
        crate::question::results_tests::check_text(&note);
    }
}
