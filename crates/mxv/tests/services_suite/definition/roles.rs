//! The roles that an sts service declares: what `mxv definition` prints of
//! them for a deployment, and what it prints for a declaration that mxv
//! refuses. The repository is the made-up `github.com/acme/orders`.

use serde_json::{Value, json};

use super::{Setup, write_text};

/// The manifest of `github.com/acme/orders`, whose server assumes a role.
const ORDERS: &str = r#"version = 1

[service.identity]
kind = "sts"
roles.orders-account = {}
env = { ORDERS_ROLE_ARN = "{role_arn.orders-account}" }

[processes.server]
argv = ["bin/orders-server"]
needs = ["identity"]
"#;

/// The same repository's manifest before it declares a role.
const WITHOUT_ROLES: &str = r#"version = 1

[service.identity]
kind = "sts"
env = { STS_URL = "{endpoint}" }

[processes.server]
argv = ["bin/orders-server"]
needs = ["identity"]
"#;

/// Returns the definition of a repository whose manifest is `manifest`.
fn definition(manifest: &str) -> Value {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[("mxv.toml", manifest)],
        "https://github.com/acme/orders.git",
    );
    setup.definition(&[])
}

#[test]
fn the_definition_names_each_role_the_unit_that_needs_it_and_the_variable_of_its_arn() {
    let data = definition(ORDERS);
    assert_eq!(data["service"], "github.com/acme/orders");
    assert_eq!(
        data["needs"],
        json!([{"name": "identity", "kind": "mxv/sts@1", "params": {"roles": {"orders-account": {}}}}])
    );
    let server = &data["units"][0];
    assert_eq!(server["address"], "github.com/acme/orders#server");
    assert_eq!(server["needs"], json!(["identity"]));
    assert_eq!(
        server["variables"],
        json!([{"name": "ORDERS_ROLE_ARN", "secret": false, "required": true, "fed_by": ["need:identity.role_arn.orders-account"]}])
    );
}

/// mxv 0.21.0, which knows no roles, prints this digest for the manifest.
#[test]
fn a_definition_without_roles_keeps_the_digest_that_mxv_0_21_0_gives_it() {
    let data = definition(WITHOUT_ROLES);
    assert_eq!(data["needs"][0]["params"], json!({}));
    assert_eq!(
        data["digest"],
        "sha256:07459581773db05db5f07802843288a0f689fdb1046e5ca44ba4ce822d060b3d"
    );
    let declared = WITHOUT_ROLES.replace(
        "kind = \"sts\"\n",
        "kind = \"sts\"\nroles.orders-account = {}\n",
    );
    assert_ne!(definition(&declared)["digest"], data["digest"]);
}

#[test]
fn each_refused_role_declaration_prints_its_line_its_reason_and_its_next_step() {
    let invalid = |line: usize, message: &str| {
        format!(
            "error: \"mxv.toml\":{line}: {message}\n  help:  fix the line of \"mxv.toml\" that the message names, then run the same command again\n  code:  mxv::manifest::invalid\n"
        )
    };
    let role = "roles.orders-account = {}";
    let cases = [
        (
            ORDERS.replace(role, "roles.\"orders/account\" = {}"),
            invalid(5, "the role (not quoted) of the service `identity` is not a role name, which holds 1 to 64 letters, digits, '-' and '_'"),
        ),
        (
            ORDERS.replace("identity", "files").replace("\"sts\"", "\"s3\""),
            invalid(5, "the service `files` of kind s3 declares `roles`, and a s3 service declares only `buckets`"),
        ),
        (
            ORDERS.replace(role, "queues.jobs = {}"),
            invalid(5, "the service `identity` of kind sts declares `queues`, and a sts service declares only `roles`"),
        ),
        (
            ORDERS.replace(role, "roles = [\"orders-account\"]"),
            invalid(5, "`service.identity.roles` holds a value of the wrong type (toml::invalid_type)"),
        ),
        (
            ORDERS.replace(role, "roles.orders-account = { policy = \"p\" }"),
            "error: \"mxv.toml\":5: the manifest has the unknown key `policy`\n  help:  rename `policy` in \"mxv.toml\", because the manifest schema does not declare it, then run the same command again\n  help:  take `policy` out of \"mxv.toml\", because the manifest schema does not declare it, then run the same command again\n  help:  run `mxv schemas show mxv/manifest/v1`\n  code:  mxv::manifest::unknown_key\n".to_owned(),
        ),
        (
            ORDERS.replace("{role_arn.orders-account}", "{role_arn.order-account}"),
            invalid(6, "the value of `ORDERS_ROLE_ARN` in the service `identity` has a placeholder that names a resource the service does not declare, such as `{table.<name>}`, or one that its kind lacks, such as `{url}` in an AWS kind or `{endpoint}` in a native kind"),
        ),
    ];
    let setup = Setup::new();
    let app = setup.repository(
        "app",
        &[("mxv.toml", ORDERS)],
        "https://github.com/acme/orders.git",
    );
    let file = app.join("mxv.toml");
    for (manifest, printed) in cases {
        write_text(&file, &manifest);
        let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
        assert_eq!((exit, stdout.as_str()), (1, ""), "{stderr}");
        assert_eq!(
            stderr.replace(&file.display().to_string(), "mxv.toml"),
            printed,
            "{manifest}"
        );
    }
}
