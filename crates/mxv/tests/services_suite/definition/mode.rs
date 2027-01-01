//! The tests of `mxv definition --mode`, which picks the starmap mode whose
//! unset rule decides each variable's `required` field, and of the
//! refusals that settle a bind to an undeclared need, an empty `--unit`
//! and a `--unit` in a checkout without mxv.toml.

use serde_json::{Value, json};

use super::{APP, SERVER_SPEC, Setup};

/// Makes `github.com/acme/app` with a server whose `MAIL_TOKEN` is
/// optional locally and required in production, as in the mockup.
fn app_with_a_production_secret(setup: &Setup) {
    let spec = SERVER_SPEC.replace(
        "unset = \"required\"\nshow = \"withheld\"",
        "unset = { local = \"optional\", production = \"required\" }\nshow = \"withheld\"",
    );
    assert_ne!(spec, SERVER_SPEC);
    setup.repository(
        "app",
        &[
            ("mxv.toml", APP),
            ("crates/server/starmap.toml", spec.as_str()),
        ],
        "https://github.com/acme/app.git",
    );
}

/// Returns whether each variable of the server unit of `data` is required,
/// by name.
fn required(data: &Value) -> Vec<(String, bool)> {
    data["units"]
        .as_array()
        .unwrap()
        .iter()
        .find(|unit| unit["address"] == "github.com/acme/app#server")
        .unwrap()["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variable| {
            (
                variable["name"].as_str().unwrap().to_owned(),
                variable["required"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[test]
fn production_is_the_default_mode_and_local_mode_makes_a_locally_optional_secret_optional() {
    let setup = Setup::new();
    app_with_a_production_secret(&setup);
    let production = setup.definition(&["--unit", "server"]);
    assert_eq!(production["mode"], "production", "{production}");
    let local = setup.definition(&["--unit", "server", "--mode", "local"]);
    assert_eq!(local["mode"], "local", "{local}");
    let expect = |mail: bool| {
        [
            ("DATABASE_URL", true),
            ("DISPATCHER_URL", true),
            ("MAIL_TOKEN", mail),
            ("PORT", true),
            ("RUST_LOG", true),
        ]
        .map(|(name, required)| (name.to_owned(), required))
        .to_vec()
    };
    assert_eq!(required(&production), expect(true));
    assert_eq!(required(&local), expect(false));
    let explicit = setup.definition(&["--unit", "server", "--mode", "production"]);
    assert_eq!(explicit, production);
}

#[test]
fn the_json_puts_mode_after_selection_and_the_text_prints_it_after_commit() {
    let setup = Setup::new();
    app_with_a_production_secret(&setup);
    let (exit, stdout, _) =
        setup.text(&["definition", "--repo", "app", "--unit", "server", "--json"]);
    assert_eq!(exit, 0, "{stdout}");
    let after = stdout
        .split_once("\"selection\"")
        .unwrap_or_else(|| panic!("no selection key in {stdout}"))
        .1;
    let between = after
        .split_once("\"mode\"")
        .unwrap_or_else(|| panic!("mode does not follow selection in {stdout}"))
        .0;
    assert_eq!(between.matches(':').count(), 1, "{stdout}");
    for (args, mode) in [(vec![], "production"), (vec!["--mode", "local"], "local")] {
        let mut all = vec!["definition", "--repo", "app", "--unit", "server"];
        all.extend(args);
        let (exit, stdout, stderr) = setup.text(&all);
        assert_eq!(exit, 0, "{stdout}{stderr}");
        let lines: Vec<&str> = stdout.lines().take(5).collect();
        assert!(lines[1].starts_with("commit     "), "{stdout}");
        assert_eq!(lines[2], format!("mode       {mode}"), "{stdout}");
        assert_eq!(lines[3], "selection  server", "{stdout}");
        assert!(lines[4].starts_with("digest     sha256:"), "{stdout}");
    }
}

#[test]
fn the_digest_covers_the_mode_and_a_repeat_run_in_one_mode_keeps_it() {
    let setup = Setup::new();
    app_with_a_production_secret(&setup);
    let production = setup.definition(&[]);
    let again = setup.definition(&["--mode", "production"]);
    let local = setup.definition(&["--mode", "local"]);
    let local_again = setup.definition(&["--mode", "local"]);
    assert_eq!(production["digest"], again["digest"]);
    assert_eq!(local["digest"], local_again["digest"]);
    assert_ne!(production["digest"], local["digest"]);
}

#[test]
fn the_digest_differs_by_mode_even_when_no_variable_s_required_field_does() {
    let setup = Setup::new();
    setup.app();
    let production = setup.definition(&[]);
    let local = setup.definition(&["--mode", "local"]);
    assert_eq!(production["units"], local["units"]);
    assert_ne!(production["digest"], local["digest"]);
}

#[test]
fn a_mode_that_starmap_does_not_have_is_a_usage_error_that_reads_nothing() {
    let setup = Setup::new();
    setup.app();
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app", "--mode", "staging"]);
    assert_eq!(exit, 2, "{stdout}{stderr}");
    assert_eq!(stdout, "");
    // crumbkit and clap write these words; mxv writes none of them.
    assert_eq!(
        stderr,
        "error: invalid value 'staging' for '--mode <MODE>' [possible values: local, production]
  help:  run `mxv definition -h`
  code:  mxv::cli::usage
"
    );
    let (exit, stdout, stderr) =
        setup.text(&["definition", "--repo", "nowhere", "--mode", "staging"]);
    assert_eq!(exit, 2, "{stdout}{stderr}");
    assert!(stderr.contains("code:  mxv::cli::usage"), "{stderr}");
}

#[test]
fn a_bind_to_a_need_that_mxv_toml_does_not_declare_fails_as_incomplete_and_names_the_bind() {
    let setup = Setup::new();
    let spec = SERVER_SPEC.replace("need = \"dispatcher-http\"", "need = \"ghost\"");
    assert_ne!(spec, SERVER_SPEC);
    setup.repository(
        "app",
        &[
            ("mxv.toml", APP),
            ("crates/server/starmap.toml", spec.as_str()),
        ],
        "https://github.com/acme/app.git",
    );
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
    assert_eq!(exit, 1, "{stdout}{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "error: mxv refuses 1 bind of a starmap file, so a definition would leave it out\n  cause: \"crates/server/starmap.toml\": the variable `DISPATCHER_URL` of the unit `server` binds the need `ghost`, and mxv.toml declares no need `ghost`\n  help:  fix each bind that a cause names, then run the same command again\n  code:  mxv::definition::incomplete\n"
    );
}

#[test]
fn an_empty_unit_name_is_a_usage_error() {
    let setup = Setup::new();
    setup.app();
    for value in ["", "server,"] {
        let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app", "--unit", value]);
        assert_eq!(exit, 2, "{value:?}: {stdout}{stderr}");
        assert_eq!(stdout, "");
        assert!(stderr.contains("code:  mxv::cli::usage"), "{stderr}");
    }
}

#[test]
fn a_unit_of_a_checkout_without_mxv_toml_says_the_checkout_has_none() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[("README.md", "App.\n")],
        "https://github.com/acme/app",
    );
    let (exit, document, _) = setup.json(&["definition", "--repo", "app", "--unit", "x"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::definition::unknown_unit");
    assert_eq!(
        document["message"],
        "the checkout has no mxv.toml, so it declares no process named `x`"
    );
    assert_eq!(document["fields"], json!({"unit": "x"}));
}

#[test]
fn a_bind_that_names_a_service_fails_as_incomplete_and_a_bind_to_a_declared_need_passes() {
    let setup = Setup::new();
    let spec = SERVER_SPEC.replace("need = \"dispatcher-http\"", "need = \"db\"");
    assert_ne!(spec, SERVER_SPEC);
    setup.repository(
        "app",
        &[
            ("mxv.toml", APP),
            ("crates/server/starmap.toml", spec.as_str()),
        ],
        "https://github.com/acme/app.git",
    );
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
    assert_eq!(exit, 1, "{stdout}{stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains(
            "\n  cause: \"crates/server/starmap.toml\": the variable `DISPATCHER_URL` of the unit `server` binds the need `db`, and mxv.toml declares no need `db`\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("code:  mxv::definition::incomplete"),
        "{stderr}"
    );
    let declared = Setup::new();
    declared.app();
    let data = declared.definition(&[]);
    assert_eq!(data["mode"], "production", "{data}");
}
