use std::path::Path;

use super::{MistakeKind, mistakes};
use crate::manifest::{Joined, Manifest};

/// Returns the warnings of the manifest `text`.
fn warnings(text: &str) -> Vec<String> {
    let path = Path::new("/repo/mxv.toml");
    let result = Manifest::parse(text, path);
    crate::manifest::raw::tests::agrees(text, &result);
    result.unwrap().warnings
}

/// Returns a manifest whose process `web` receives the port `web` as
/// `PORT`, with `argv` as its command and `more` below its table.
fn web(argv: &str, more: &str) -> String {
    format!(
        "ports = [\"web\", \"api\"]\n\n[processes.web]\nargv = {argv}\nports = {{ PORT = \"web\" }}\n{more}"
    )
}

/// Returns the line, kind and message of each mistake of `text` in the
/// checkout `checkout`.
fn found(text: &str, checkout: &Path) -> Vec<(Option<usize>, MistakeKind, String)> {
    let path = checkout.join("mxv.toml");
    let manifest = Manifest::parse_at(text, &path, checkout, &Joined::default()).unwrap();
    mistakes(text, &manifest, checkout)
        .into_iter()
        .map(|mistake| (mistake.line, mistake.kind, mistake.message))
        .collect()
}

#[test]
fn a_port_placeholder_in_argv_warns_and_names_the_variable_that_already_holds_the_port() {
    assert_eq!(
        warnings(&web("[\"serve\", \"--listen=127.0.0.1:{port.web}\"]", "")),
        [
            "\"/repo/mxv.toml\":4: the `argv` of the process `web` passes `{port.web}` on as text, because mxv replaces it only in the `env` of a process; write `argv = [\"sh\", \"-c\", \"exec <program> \\\"$PORT\\\"\"]`"
        ]
    );
}

#[test]
fn a_port_placeholder_in_build_of_a_port_that_the_process_lacks_says_which_variable_to_add() {
    let text = web(
        "[\"serve\"]",
        "build = [\"make\", \"API={port.api}\", \"{port.api}\"]\n",
    );
    assert_eq!(
        warnings(&text),
        [
            "\"/repo/mxv.toml\":6: the `build` of the process `web` passes `{port.api}` on as text, because mxv replaces it only in the `env` of a process; add `PORT_API = \"api\"` to its `ports` and write `build = [\"sh\", \"-c\", \"exec <program> \\\"$PORT_API\\\"\"]`"
        ]
    );
}

#[test]
fn the_variable_to_add_for_a_port_is_one_that_the_process_does_not_set() {
    for (env, variable) in [
        ("PORT_WEB = \"9\"", "PORT"),
        ("PORT_WEB = \"9\", PORT = \"9\"", "<NAME>"),
    ] {
        let text = format!(
            "ports = [\"web\"]\n[processes.web]\nargv = [\"serve\", \"{{port.web}}\"]\nenv = {{ {env} }}\n"
        );
        let [warning] = &warnings(&text)[..] else {
            panic!("{env}");
        };
        assert!(
            warning.contains(&format!("add `{variable} = \"web\"` to its `ports`")),
            "{warning}"
        );
    }
}

#[test]
fn the_variable_to_add_for_a_port_is_one_that_no_needed_service_sets() {
    let text = "ports = [\"web\"]\n[processes.web]\nargv = [\"serve\", \"{port.web}\"]\nneeds = [\"db\"]\n\n[service.db]\nkind = \"postgres\"\nenv = { PORT_WEB = \"{host_port}\" }\n";
    let [warning] = &warnings(text)[..] else {
        panic!("one warning");
    };
    assert!(
        warning.contains("add `PORT = \"web\"` to its `ports`"),
        "{warning}"
    );
}

#[test]
fn a_port_placeholder_in_the_env_of_a_container_warns_and_names_the_containers_own_port() {
    let text = "ports = [\"web\", \"api\"]\n\n[containers.web]\nimage = \"nginx:1.27\"\nports = { 80 = \"web\" }\n\n[containers.web.env]\nSELF = \"http://127.0.0.1:{port.web}\"\nAPI = \"http://127.0.0.1:{port.api}\"\nTYPO = \"{port.nope}\"\n";
    assert_eq!(
        warnings(text),
        [
            "\"/repo/mxv.toml\":8: the variable `SELF` of the container `web` passes `{port.web}` on as text, because mxv replaces it only in the `env` of a process; write `80`, the port inside the container",
            "\"/repo/mxv.toml\":9: the variable `API` of the container `web` passes `{port.api}` on as text, because mxv replaces it only in the `env` of a process; run the program that needs the port as a process",
        ]
    );
}

#[test]
fn text_that_only_looks_like_a_placeholder_of_a_declared_port_gets_no_warning() {
    for argv in [
        // The port is not declared.
        "[\"serve\", \"{port.nope}\"]",
        // The brace is doubled, as an `env` value writes a literal one.
        "[\"render\", \"{{port.web}}\"]",
        // The program has placeholders of its own.
        "[\"java\", \"--server.port=${port.web}\"]",
        "[\"serve\", \"port.web\"]",
        "[\"serve\", \"{port.web\"]",
        // The text is a script, which can hold any text.
        "[\"sh\", \"-c\", \"echo '{port.web}'\"]",
        "[\"/usr/bin/env\", \"bash\", \"-o\", \"pipefail\", \"-ec\", \"echo '{port.web}'\"]",
    ] {
        assert_eq!(warnings(&web(argv, "")), [""; 0], "{argv}");
    }
}

#[test]
fn a_port_placeholder_after_a_shells_script_or_beside_a_script_file_warns() {
    for argv in [
        "[\"sh\", \"-c\", \"exec serve \\\"$1\\\"\", \"sh\", \"{port.web}\"]",
        "[\"bash\", \"serve.sh\", \"{port.web}\"]",
        "[\"serve\", '{\"port\": {port.web}}']",
        // Only a shell takes a script after `-c`.
        "[\"just\", \"web\", \"-c\", \"{port.web}\"]",
    ] {
        let [warning] = &warnings(&web(argv, ""))[..] else {
            panic!("{argv}");
        };
        assert!(warning.contains("`{port.web}`"), "{warning}");
    }
}

#[test]
fn a_word_that_is_a_received_variable_warns_when_no_shell_reads_argv() {
    assert_eq!(
        warnings(&web("[\"serve\", \"--port\", \"$PORT\", \"$PORT\"]", "")),
        [
            "\"/repo/mxv.toml\":4: mxv runs the `argv` of the process `web` without a shell, so a program that does not expand `$PORT` itself receives it as text; let the program read the variable from its environment or, when the value is no secret, write `argv = [\"sh\", \"-c\", \"exec <program> \\\"$PORT\\\"\"]`"
        ]
    );
}

#[test]
fn a_word_names_a_variable_of_env_of_a_service_or_of_the_callers_environment_too() {
    let more = "env = { API_URL = \"http://127.0.0.1:{port.api}\" }\nneeds = [\"db\"]\n\n[service.db]\nkind = \"postgres\"\nenv = { DATABASE_URL = \"{url}\" }\n";
    for name in ["API_URL", "DATABASE_URL", "PGHOST", "HOME", "TMPDIR"] {
        let text = web(&format!("[\"serve\", \"${name}\"]"), more);
        let [warning] = &warnings(&text)[..] else {
            panic!("{name}");
        };
        assert!(warning.contains(&format!("expand `${name}`")), "{warning}");
    }
}

#[test]
fn a_word_names_the_proxys_variables_only_in_a_manifest_with_routes() {
    let text = web("[\"serve\", \"$MXV_URL\"]", "listen = \"web\"\n");
    assert_eq!(warnings(&text), [""; 0]);
    let routed = format!("routes = [\"web\"]\n{text}");
    assert_eq!(warnings(&routed).len(), 1);
}

#[test]
fn a_dollar_word_that_can_be_meant_as_text_gets_no_warning() {
    for argv in [
        // The process receives no such variable.
        "[\"serve\", \"$OTHER\"]",
        // Only a part of the word is a variable.
        "[\"serve\", \"--port=$PORT\"]",
        "[\"serve\", \"$PORT/\"]",
        "[\"serve\", \"$\"]",
        // A shell reads the word, or an argument of its script.
        "[\"sh\", \"-c\", \"$PORT\"]",
        "[\"/bin/bash\", \"serve.sh\", \"$PORT\"]",
        "[\"env\", \"sh\", \"-c\", \"$PORT\"]",
        // envsubst takes the names of the variables that it replaces.
        "[\"envsubst\", \"$PORT\"]",
        // just puts the word in the script of a recipe.
        "[\"just\", \"dev\", \"$PORT\"]",
    ] {
        assert_eq!(warnings(&web(argv, "")), [""; 0], "{argv}");
    }
}

#[test]
fn a_name_that_can_be_a_secret_is_left_out_of_a_warning() {
    let text = "ports = [\"tok_FAKE91abc\"]\n[processes.web]\nargv = [\"serve\", \"--key=hunter2:{port.tok_FAKE91abc}\", \"$tok_FAKE92abc\"]\nenv = { tok_FAKE92abc = \"x\" }\n";
    let told = warnings(text);
    assert_eq!(told.len(), 2, "{told:?}");
    for warning in told {
        assert!(!warning.contains("FAKE"), "{warning}");
        assert!(!warning.contains("hunter2"), "{warning}");
    }
}

#[test]
fn the_units_of_a_workspace_manifest_get_the_warning_for_a_port_of_a_joined_manifest() {
    let joined = Joined {
        ports: vec!["app-http".to_owned()],
        ..Joined::default()
    };
    let manifest = Manifest::parse_joining(
        "[processes.proxy]\nargv = [\"caddy\", \"{port.app-http}\"]\n",
        Path::new("/work/mxv.toml"),
        &joined,
    )
    .unwrap();
    assert_eq!(manifest.warnings.len(), 1, "{:?}", manifest.warnings);
    assert!(manifest.warnings[0].contains("PORT_APP_HTTP = \"app-http\""));
}

#[test]
fn a_word_names_a_variable_that_the_starmap_file_provides() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    crate::testing::write(
        checkout.join("starmap.toml"),
        "[variables.API_URL]\npurpose = \"The URL of the api.\"\ntype = \"url\"\nunset = \"required\"\nshow = \"shown\"\nsource = \"provided\"\nbind = { provided = \"multiverse/url\", process = \"web\" }\n\n[variables.LEVEL]\npurpose = \"The log level.\"\ntype = \"string\"\nunset = \"optional\"\nshow = \"shown\"\nsource = \"setting\"\n",
    );
    let text = web(
        "[\"serve\", \"$API_URL\", \"$LEVEL\"]",
        "listen = \"web\"\n",
    );
    let told = found(&text, &checkout);
    let [(line, kind, message)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(
        (*line, *kind),
        (Some(4), MistakeKind::VariableWord),
        "{message}"
    );
    assert!(message.contains("`$API_URL`"), "{message}");
}

#[test]
fn a_word_names_a_secret_of_the_starmap_file() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().canonicalize().unwrap();
    crate::testing::write(
        checkout.join("starmap.toml"),
        "[variables.API_TOKEN]\npurpose = \"The token of the API.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://acme-staging/partner/token\" }\n",
    );
    let told = found(&web("[\"serve\", \"$API_TOKEN\"]", ""), &checkout);
    let [(_, MistakeKind::VariableWord, message)] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        message.contains("let the program read the variable from its environment"),
        "{message}"
    );
}

#[test]
fn the_mistakes_of_a_file_are_every_kind_in_the_order_of_their_lines() {
    let text = "ports = [\"web\", \"ghost\"]\nroutes = [\"web\", \"ghost\"]\n\n[workspace]\nrepo = [\"github.com/acme/auth\"]\n\n[processes.web]\nargv = [\"serve\", \"{port.web}\", \"$PORT\"]\nports = { PORT = \"web\" }\nlisten = \"web\"\n";
    let told = found(text, Path::new("/nowhere"));
    let places: Vec<_> = told.iter().map(|(line, kind, _)| (*line, *kind)).collect();
    assert_eq!(
        places,
        [
            (Some(2), MistakeKind::UnservedRoute),
            (Some(5), MistakeKind::WorkspaceTable),
            (Some(8), MistakeKind::PortPlaceholder),
            (Some(8), MistakeKind::VariableWord),
        ]
    );
    assert_eq!(
        told[0].2,
        "no unit of this file listens on, publishes or receives the port of the route `ghost`, so it leads nowhere unless the workspace manifest serves it; name the port in the `listen` of the process or the `ports` of the container that serves it"
    );
    assert_eq!(
        told[1].2,
        "the manifest has the unknown key `repo`; only `mxv new --from` reads `[workspace]`, and it refuses this table"
    );
}

#[test]
fn a_route_that_a_unit_listens_on_publishes_or_receives_is_no_mistake() {
    let text = "ports = [\"web\", \"second\", \"third\", \"db\", \"task-only\"]\nroutes = [\"web\", \"second\", \"third\", \"db\"]\n\n[processes.web]\nargv = [\"serve\"]\nports = { PORT = \"web\", SECOND = \"second\" }\nenv = { THIRD = \"127.0.0.1:{port.third}\" }\nlisten = \"web\"\n\n[containers.db]\nimage = \"nginx:1.27\"\nports = { 80 = \"db\" }\n";
    assert_eq!(found(text, Path::new("/nowhere")), []);
}
