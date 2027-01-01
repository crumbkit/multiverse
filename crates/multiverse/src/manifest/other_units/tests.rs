use std::path::Path;

use crate::manifest::{Manifest, ManifestError, ManifestProblem, OtherUnit};
use crate::testing::{merged, texts};

fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let result = Manifest::parse(text, Path::new("/repo/mxv.toml"));
    crate::manifest::raw::tests::agrees(text, &result);
    result
}

fn invalid(text: &str) -> (Option<usize>, String) {
    let error = parse(text).unwrap_err();
    let ManifestProblem::Invalid { message } = error.problem else {
        panic!("{error:?}");
    };
    (error.line, message)
}

fn other(checkout: &str, unit: &str, line: usize) -> OtherUnit {
    OtherUnit {
        checkout: checkout.to_owned(),
        unit: unit.to_owned(),
        line: Some(line),
    }
}

#[test]
fn a_unit_of_another_checkout_in_depends_on_is_kept_apart_from_the_files_own_units() {
    let manifest = parse(
        "[processes.db]\nargv = [\"true\"]\n\n[processes.web]\nargv = [\"true\"]\ndepends_on = [\"db\", \"auth/api\"]\n",
    )
    .unwrap();
    let web = &manifest.processes["web"];
    assert_eq!(texts(&web.depends_on), ["db"]);
    assert_eq!(web.other_units, [other("auth", "api", 6)]);
    assert_eq!(web.other_units[0].reference(), "auth/api");
}

#[test]
fn a_name_with_a_slash_that_is_not_two_valid_names_is_refused_at_parse() {
    for value in [
        "auth/",
        "/api",
        "auth/api/v2",
        "auth/a.pi",
        "a:b/api",
        "./api",
    ] {
        let (line, message) = invalid(&format!(
            "[processes.web]\nargv = [\"true\"]\ndepends_on = [{value:?}]\n"
        ));
        assert_eq!(line, Some(3), "{value}");
        assert!(
            message.starts_with("`web` names ")
                && message.ends_with(", which is not `<checkout>/<unit>` with two valid names"),
            "{value}: {message}"
        );
    }
}

#[test]
fn a_oneshot_process_parses_and_a_process_without_the_key_is_not_one() {
    let manifest = parse(
        "[processes.seed]\nargv = [\"true\"]\noneshot = true\ndepends_on = [\"auth/api\"]\n\n[processes.web]\nargv = [\"true\"]\n",
    )
    .unwrap();
    assert!(manifest.processes["seed"].oneshot);
    assert!(!manifest.processes["web"].oneshot);
}

#[test]
fn a_oneshot_with_listen_hosts_or_a_ready_table_is_refused() {
    let base = "ports = [\"web\"]\nroutes = [\"web\"]\n\n[processes.seed]\nargv = [\"true\"]\nports = { PORT = \"web\" }\noneshot = true\n";
    for extra in [
        "listen = \"web\"\n",
        "ready = { timeout_seconds = 300 }\n",
        "hosts = [\"seed.localhost\"]\n",
    ] {
        let (line, message) = invalid(&format!("{base}{extra}"));
        assert_eq!(line, Some(7), "{extra}");
        assert_eq!(
            message,
            "the oneshot `seed` may not take `listen`, `hosts` or a `ready` table, because it is ready when it exits with status 0",
            "{extra}"
        );
    }
}

#[test]
fn oneshot_false_is_a_long_running_process_that_may_listen() {
    let manifest = parse(
        "ports = [\"web\"]\n\n[processes.web]\nargv = [\"true\"]\nports = { PORT = \"web\" }\nlisten = \"web\"\noneshot = false\n",
    )
    .unwrap();
    assert!(!manifest.processes["web"].oneshot);
}

#[test]
fn renaming_a_manifest_keeps_the_units_of_other_checkouts_and_the_oneshot_key() {
    let manifest =
        parse("[processes.seed]\nargv = [\"true\"]\noneshot = true\ndepends_on = [\"auth/api\"]\n")
            .unwrap();
    let renamed = merged(&manifest, "web");
    let seed = &renamed.processes["web-seed"];
    assert!(seed.oneshot);
    assert_eq!(seed.other_units, [other("auth", "api", 4)]);
    assert!(seed.depends_on.is_empty());
}
