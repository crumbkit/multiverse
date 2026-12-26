use std::path::Path;

use crate::error::Error;
use crate::manifest::Manifest;
use crate::printable::in_quotes;
use crate::template::{Found, Template, find};
use crate::testing::write;

const APP: &str = "ports = [\"web\"]\n\n[processes.web]\nargv = [\"npm\", \"run\", \"dev\"]\nports = { PORT = \"web\" }\n\n[template]\norigins = [\"github.com/acme/app\"]\n\n[app]\nname = \"app\"\n";

fn templates(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        write(dir.path().join(name), text);
    }
    dir
}

fn search(dir: &Path, url: &str) -> Result<Found, Error> {
    find(
        dir,
        &crate::RepoUrl::from_remote(url).unwrap().url().clone(),
        Path::new("/home/someone/app"),
        Path::new("/nonexistent/mxv"),
    )
}

fn found(dir: &Path, url: &str) -> Result<Option<Template>, Error> {
    search(dir, url).map(|found| found.template)
}

#[test]
fn a_template_matches_the_https_and_ssh_forms_of_its_origin() {
    let dir = templates(&[("app.toml", APP)]);
    for url in [
        "https://github.com/acme/app.git",
        "git@github.com:acme/app",
        "ssh://git@github.com:22/acme/app",
    ] {
        let template = found(dir.path(), url).unwrap().unwrap();
        assert_eq!(template.path, dir.path().join("app.toml"), "{url}");
    }
    assert_eq!(
        found(dir.path(), "https://github.com/acme/other").unwrap(),
        None
    );
}

#[test]
fn the_copied_text_has_no_template_table_and_keeps_the_rest_untouched() {
    let dir = templates(&[("app.toml", APP)]);
    let template = found(dir.path(), "https://github.com/acme/app")
        .unwrap()
        .unwrap();
    assert!(
        !template.manifest.text().contains("[template]"),
        "{}",
        template.manifest.text()
    );
    assert!(
        !template.manifest.text().contains("origins"),
        "{}",
        template.manifest.text()
    );
    assert!(
        template.manifest.text().contains("[app]\nname = \"app\"\n"),
        "{}",
        template.manifest.text()
    );
    assert!(
        template.manifest.text().starts_with("ports = [\"web\"]\n"),
        "{}",
        template.manifest.text()
    );
    let manifest = Manifest::parse(template.manifest.text(), Path::new("/x/mxv.toml")).unwrap();
    assert_eq!(manifest.ports, ["web"]);
}

#[test]
fn a_missing_directory_holds_no_template_and_other_files_are_ignored() {
    assert_eq!(
        found(
            Path::new("/nonexistent/templates"),
            "https://github.com/acme/app"
        )
        .unwrap(),
        None
    );
    let dir = templates(&[("notes.md", "not a template")]);
    assert_eq!(
        found(dir.path(), "https://github.com/acme/app").unwrap(),
        None
    );
}

#[test]
fn templates_are_read_in_name_order_and_only_when_they_end_in_toml() {
    let dir = templates(&[
        ("c.toml", "not a manifest"),
        ("a.toml", "not a manifest"),
        ("b.toml.bak", "not a manifest"),
        ("b.toml", "not a manifest"),
    ]);
    let found = search(dir.path(), "https://github.com/acme/app").unwrap();
    let named: Vec<bool> = ["a.toml", "b.toml", "c.toml"]
        .iter()
        .zip(&found.skipped)
        .map(|(name, skipped)| {
            skipped.contains(&format!("\"{}\"", dir.path().join(name).display()))
        })
        .collect();
    assert_eq!(named, [true; 3], "{:?}", found.skipped);
    assert_eq!(found.skipped.len(), 3, "{:?}", found.skipped);
}

#[test]
fn a_file_in_place_of_the_directory_of_templates_fails_as_inaccessible_and_names_it() {
    let dir = templates(&[("templates", "a file")]);
    let path = dir.path().join("templates");
    let error = found(&path, "https://github.com/acme/app").unwrap_err();
    assert!(
        matches!(&error, Error::Inaccessible { path: named, .. } if *named == path),
        "{error:?}"
    );
}

#[test]
fn two_templates_that_list_one_origin_fail_as_ambiguous_and_name_both() {
    let other = APP.replace("github.com/acme/app", "git@github.com:acme/app.git");
    let dir = templates(&[("a.toml", APP), ("b.toml", &other)]);
    let error = found(dir.path(), "https://someone:token@github.com/acme/app").unwrap_err();
    let Error::TemplateAmbiguous { origin, templates } = error else {
        panic!("{error:?}");
    };
    assert_eq!(origin, "https://github.com/acme/app");
    assert_eq!(
        templates,
        [dir.path().join("a.toml"), dir.path().join("b.toml")]
    );
}

#[test]
fn a_malformed_template_that_lists_the_origin_fails_as_invalid_and_names_its_file() {
    for (text, reason) in [
        (
            "[template]\norigins = [\"github.com/acme/app\"]\nports = [\"web\"]\n",
            "a key after the header",
        ),
        (
            "template = { origins = [\"github.com/acme/app\"] }\n",
            "an inline table",
        ),
        (
            "[template]\norigins = [\"github.com/acme/app\"]\n[processes.web]\nargv = \"npm\"\n",
            "an invalid manifest",
        ),
    ] {
        let dir = templates(&[("app.toml", text)]);
        let error = found(dir.path(), "https://github.com/acme/app").unwrap_err();
        assert!(
            matches!(&error, Error::TemplateInvalid { path, .. } if *path == dir.path().join("app.toml")),
            "{reason}: {error:?}"
        );
    }
}

#[test]
fn a_malformed_template_that_does_not_list_the_origin_is_skipped_with_a_warning() {
    for (text, reason) in [
        ("ports = [\"web\"]\n", "no [template] table"),
        ("[template]\norigins = []\n", "no origins"),
        (
            "[template]\norigins = \"github.com/acme/app\"\n",
            "origins not a list",
        ),
        ("ports = \n", "not TOML"),
        (
            "[template]\norigins = [\"github.com/acme/other\"]\nports = [\"web\"]\n",
            "another origin",
        ),
    ] {
        let dir = templates(&[("a.toml", text), ("b.toml", APP)]);
        let found = search(dir.path(), "https://github.com/acme/app").unwrap();
        assert_eq!(
            found.template.map(|template| template.path),
            Some(dir.path().join("b.toml")),
            "{reason}"
        );
        assert_eq!(found.skipped.len(), 1, "{reason}: {:?}", found.skipped);
        assert!(
            found.skipped[0].starts_with(&format!(
                "mxv skipped the template \"{}\"",
                dir.path().join("a.toml").display()
            )),
            "{reason}: {:?}",
            found.skipped
        );
    }
}

/// The sentence that says what a `[template]` table holds.
const SHAPE: &str = "the template needs a top-level [template] table that holds only `origins`, a list of the origin URLs it is for, such as `origins = [\"github.com/acme/app\"]`, and the manifest's own top-level keys, such as `ports`, come before every table";

/// Returns what [`find`] says of the one template `text` for the origin
/// `github.com/acme/app`: the message of its failure and whether the
/// search failed with it, or skipped the template.
fn refusal(text: &str) -> (String, bool) {
    let dir = templates(&[("app.toml", text)]);
    let file = dir.path().join("app.toml");
    match search(dir.path(), "https://github.com/acme/app") {
        Err(Error::TemplateInvalid { path, message }) => {
            assert_eq!(path, file);
            (message, true)
        }
        Err(error) => panic!("{error:?}"),
        Ok(found) => {
            assert_eq!(found.template, None, "{text}");
            let skipped = format!(
                "mxv skipped the template \"{}\", which it cannot use: ",
                file.display()
            );
            let message = found.skipped[0].strip_prefix(&skipped);
            (message.unwrap().to_owned(), false)
        }
    }
}

#[test]
fn a_template_table_of_another_shape_says_the_shape_and_fails_only_when_its_origins_name_the_repository()
 {
    for (table, fails) in [
        ("", false),
        ("[[template]]\norigins = [\"github.com/acme/app\"]", false),
        ("[template]", false),
        ("[template]\nports = [\"web\"]", false),
        ("[template]\norigins = []", false),
        ("[template]\norigins = \"github.com/acme/app\"", false),
        ("[template]\norigins = [\"github.com/acme/app\", 7]", false),
        (
            "[template]\norigins = [\"github.com/acme/app\", 2026-12-24T10:00:00Z]",
            false,
        ),
        (
            "[template]\norigins = [\"github.com/acme/app\", 2026-12-24]",
            false,
        ),
        ("[template]\norigins = [2026-12-24T10:00:00Z]", false),
        (
            "[template]\norigins = [\"github.com/acme/app\", \" \"]",
            false,
        ),
        (
            "[template]\norigins = [\"github.com/acme/app\", \"https://\"]\nname = \"app\"",
            false,
        ),
        (
            "[template]\norigins = [\"github.com/acme/other\"]\nname = \"app\"",
            false,
        ),
        (
            "[template]\norigins = [\"github.com/acme/app\"]\nname = \"app\"",
            true,
        ),
        (
            "[template]\norigins = [\" github.com/acme/app \"]\nsince = 2026-12-24T10:00:00Z",
            true,
        ),
        (
            "[template]\norigins = [\"github.com/acme/app\"]\n[template.more]\nname = \"app\"",
            true,
        ),
    ] {
        assert_eq!(refusal(table), (SHAPE.to_owned(), fails), "{table}");
    }
}

#[test]
fn a_template_key_that_is_no_table_is_skipped_as_an_unknown_key_of_the_manifest() {
    for key in [
        "template = \"github.com/acme/app\"",
        "template = [[\"github.com/acme/app\"]]",
    ] {
        let (message, failed) = refusal(key);
        assert!(
            message.ends_with("the manifest has the unknown key `template`"),
            "{key}: {message}"
        );
        assert!(!failed, "{key}");
    }
}

#[test]
fn an_origin_that_names_no_repository_is_quoted_as_written_and_its_template_is_skipped() {
    let text = "[template]\norigins = [\"github.com/acme/app\", \" https://example.com \"]\n";
    assert_eq!(
        refusal(text),
        (
            "the origin \"https://example.com\" of the [template] table names no repository"
                .to_owned(),
            false
        )
    );
}

#[test]
fn a_template_with_a_number_that_toml_cannot_hold_is_skipped_with_the_words_of_the_parser() {
    let text = format!("{APP}port = 99999999999999999999\n");
    let words = text.parse::<toml::Table>().unwrap_err();
    assert_eq!(refusal(&text), (in_quotes(words.message().trim()), false));
}

#[test]
fn a_template_that_is_a_symbolic_link_is_never_copied() {
    let dir = templates(&[("real.txt", APP)]);
    std::os::unix::fs::symlink(dir.path().join("real.txt"), dir.path().join("app.toml")).unwrap();
    let error = found(dir.path(), "https://github.com/acme/app").unwrap_err();
    assert!(
        matches!(&error, Error::TemplateInvalid { message, .. } if message.contains("symbolic link")),
        "{error:?}"
    );
    let found = search(dir.path(), "https://github.com/acme/other").unwrap();
    assert_eq!(found.template, None);
    assert_eq!(found.skipped.len(), 1, "{:?}", found.skipped);
}

#[test]
fn a_template_under_the_root_of_the_workspaces_is_never_copied() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app/templates");
    std::fs::create_dir_all(&dir).unwrap();
    write(dir.join("app.toml"), APP);
    let error = find(
        &dir,
        &crate::RepoUrl::parse("https://github.com/acme/app").unwrap(),
        Path::new("/home/someone/app"),
        root.path(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, Error::TemplateInvalid { message, .. } if message.contains("root of the workspaces")),
        "{error:?}"
    );
}

#[test]
fn the_copied_text_keeps_the_comments_of_the_template_table() {
    let text = "ports = [\"web\"]\n\n[template]\n# Only for the app.\norigins = [\"github.com/acme/app\"]\n\n# The web server.\n[processes.web]\nargv = [\"true\"]\n";
    let dir = templates(&[("app.toml", text)]);
    let template = found(dir.path(), "https://github.com/acme/app")
        .unwrap()
        .unwrap();
    assert_eq!(
        template.manifest.text(),
        "ports = [\"web\"]\n\n# Only for the app.\n\n# The web server.\n[processes.web]\nargv = [\"true\"]\n"
    );
}

#[test]
fn digits_after_the_colon_of_an_origin_without_a_scheme_are_a_port() {
    let text = APP.replace("github.com/acme/app", "github.com:443/acme/app");
    let dir = templates(&[("app.toml", &text)]);
    assert!(
        found(dir.path(), "https://github.com/acme/app")
            .unwrap()
            .is_some()
    );
    let scp = APP.replace("github.com/acme/app", "github.com:acme/app");
    let dir = templates(&[("app.toml", &scp)]);
    assert!(
        found(dir.path(), "git@github.com:acme/app")
            .unwrap()
            .is_some()
    );
}
