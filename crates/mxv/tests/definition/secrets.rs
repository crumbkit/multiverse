//! The test that `mxv definition` prints no value of a variable, no secret
//! reference, no `[secrets.*]` table and no password of the origin, and
//! that it prints the words of a command as mxv.toml writes them.

use serde_json::json;

use crate::Setup;

/// A manifest with a token-shaped constant, a `[secrets.*]` table with a
/// source and a token typed into a word of `argv`.
const MANIFEST: &str = r#"version = 1
ports = ["http"]

[processes.server]
argv = ["./server", "--token=argv-token-77"]
ports = { PORT = "http" }
listen = "http"
env = { API_KEY = "sk_live_constant_55" }

[secrets.GH_TOKEN]
source = "env"
variable = "SECRET_SOURCE_VARIABLE_66"
"#;

/// A starmap file whose secret names a 1Password reference.
const SPEC: &str = r#"[variables.GH_TOKEN]
purpose = "The token that the server calls GitHub with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-secret-vault/github/token" }
"#;

#[test]
fn no_variable_value_secret_reference_secret_source_or_origin_password_is_printed() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[("mxv.toml", MANIFEST), ("starmap.toml", SPEC)],
        "https://someone:hunter2-password@github.com/acme/app.git",
    );
    let (exit, document, json_stderr) = setup.json(&["definition", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}{json_stderr}");
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
    assert_eq!(exit, 0, "{stdout}{stderr}");
    let printed = format!("{document}{json_stderr}{stdout}{stderr}");
    for secret in [
        "sk_live_constant_55",
        "op://",
        "acme-secret-vault",
        "SECRET_SOURCE_VARIABLE_66",
        "hunter2-password",
        "someone",
        "secrets",
    ] {
        assert!(!printed.contains(secret), "{secret} in {printed}");
    }
    let server = &document["data"]["units"][0];
    assert_eq!(server["argv"], json!(["./server", "--token=argv-token-77"]));
    assert_eq!(
        server["variables"],
        json!([
            {"name": "API_KEY", "secret": false, "required": true, "fed_by": ["constant"]},
            {"name": "GH_TOKEN", "secret": true, "required": true, "fed_by": ["environment"]},
            {"name": "PORT", "secret": false, "required": true, "fed_by": ["port:http"]}
        ])
    );
}
