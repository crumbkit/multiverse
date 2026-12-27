use std::collections::BTreeMap;
use std::path::Path;

use crate::manifest::{Joined, Manifest, ManifestError, ManifestProblem};
use crate::service::{Backend, Collation, Extension, Placeholder, ServiceKind};
use crate::testing::merged;

fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let result = Manifest::parse(text, Path::new("/repo/mxv.toml"));
    crate::manifest::raw::tests::agrees(text, &result);
    result
}

/// Returns the line and the message of an invalid manifest.
fn invalid(text: &str) -> (Option<usize>, String) {
    let error = parse(text).unwrap_err();
    let ManifestProblem::Invalid { message } = error.problem else {
        panic!("expected an invalid manifest, got {:?}", error.problem);
    };
    (error.line, message)
}

const SERVICES: &str = r#"
ports = ["api"]

[service.store]
kind = "dynamodb"
tables.inbox = { hash = "pk:S", range = "sk:S", ttl = "expires" }
env = { INBOX_TABLE = "{table.inbox}", INBOX_DYNAMODB_PORT = "{port}" }

[service.mail]
kind = "s3"
buckets = ["inbox-mail"]
env = { MAIL_BUCKET = "{bucket.inbox-mail}", MAIL_S3 = "{host_port}" }

[service.jobs]
kind = "sqs"
queues.jobs = { visibility_timeout_seconds = 120 }
env = { JOBS_URL = "{queue_url.jobs}" }

[service.keys]
kind = "kms"
keys = ["inbox-mail"]
env = { MAIL_KEY = "{key.inbox-mail}" }

[processes.worker]
argv = ["worker"]
needs = ["store", "mail", "jobs", "keys"]

[processes.api]
argv = ["api"]
ports = { PORT = "api" }
listen = "api"
"#;

#[test]
fn a_manifest_declares_services_of_each_kind_with_their_resources_and_variables() {
    let manifest = parse(SERVICES).unwrap();
    let store = &manifest.services["store"];
    assert_eq!(store.kind, ServiceKind::Dynamodb);
    let inbox = &store.tables["inbox"];
    assert_eq!(inbox.hash.name, "pk");
    assert_eq!(inbox.range.as_ref().unwrap().name, "sk");
    assert_eq!(inbox.ttl.as_deref(), Some("expires"));
    assert!(manifest.services["mail"].buckets.contains("inbox-mail"));
    assert_eq!(
        manifest.services["jobs"].queues["jobs"].visibility_timeout_seconds,
        Some(120)
    );
    assert!(manifest.services["keys"].keys.contains("inbox-mail"));
    assert_eq!(
        manifest.processes["worker"].needs,
        ["store", "mail", "jobs", "keys"]
    );
    assert!(manifest.processes["api"].needs.is_empty());
}

#[test]
fn a_manifest_with_services_adds_each_backend_to_the_port_ledger_and_its_apps() {
    let manifest = parse(SERVICES).unwrap();
    assert_eq!(
        manifest.backends().into_iter().collect::<Vec<_>>(),
        [Backend::Services, Backend::Rustack]
    );
    assert_eq!(manifest.ledger_ports(), ["api", "mxv-dynamodb", "mxv-aws"]);
    assert_eq!(
        manifest.service_apps(),
        ["mxv-services", "mxv-aws", "mxv-provision"]
    );
}

#[test]
fn a_manifest_of_one_s3_service_runs_only_mxv_aws() {
    let manifest = parse("[service.mail]\nkind = \"s3\"\nbuckets = [\"inbox-mail\"]\n").unwrap();
    assert_eq!(manifest.ledger_ports(), ["mxv-aws"]);
    assert_eq!(manifest.service_apps(), ["mxv-aws", "mxv-provision"]);
}

#[test]
fn a_manifest_of_services_alone_is_valid() {
    let manifest =
        parse("[service.store]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\n")
            .unwrap();
    assert!(manifest.processes.is_empty() && manifest.containers.is_empty());
    assert_eq!(manifest.services.len(), 1);
}

#[test]
fn a_process_that_needs_services_receives_their_variables_and_one_that_needs_none_receives_none() {
    let manifest = parse(SERVICES).unwrap();
    let ports = BTreeMap::from([
        ("mxv-dynamodb".to_owned(), 41_000),
        ("mxv-aws".to_owned(), 41_001),
    ]);
    let login = crate::service::Login::of("worker", None);
    let worker = manifest.service_variables(&manifest.processes["worker"], &ports, &login);
    let expected = [
        ("AWS_ACCESS_KEY_ID", "test"),
        ("AWS_CONFIG_FILE", "/dev/null"),
        ("AWS_EC2_METADATA_DISABLED", "true"),
        ("AWS_ENDPOINT_URL", "http://127.0.0.1:9"),
        ("AWS_ENDPOINT_URL_DYNAMODB", "http://127.0.0.1:41000"),
        ("AWS_ENDPOINT_URL_KMS", "http://127.0.0.1:41001"),
        ("AWS_ENDPOINT_URL_S3", "http://127.0.0.1:41001"),
        ("AWS_ENDPOINT_URL_SQS", "http://127.0.0.1:41001"),
        ("AWS_REGION", "us-east-1"),
        ("AWS_SECRET_ACCESS_KEY", "test"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
        ("INBOX_DYNAMODB_PORT", "41000"),
        ("INBOX_TABLE", "inbox"),
        ("JOBS_URL", "http://127.0.0.1:41001/000000000000/jobs"),
        ("MAIL_BUCKET", "inbox-mail"),
        ("MAIL_KEY", "alias/inbox-mail"),
        ("MAIL_S3", "127.0.0.1:41001"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(worker, BTreeMap::from(expected));
    assert!(
        manifest
            .service_variables(&manifest.processes["api"], &ports, &login)
            .is_empty()
    );
}

#[test]
fn an_unknown_kind_fails_with_its_line() {
    let (line, message) = invalid("\n[service.x]\nkind = \"memcached\"\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("`memcached`"), "{message}");
    assert!(message.contains("postgres"), "{message}");
}

/// A manifest with the postgres service `db`, which binds DATABASE_URL,
/// and the process `web`, which needs it, followed by `rest`.
fn postgres(rest: &str) -> String {
    format!(
        "[service.db]\nkind = \"postgres\"\nenv = {{ DATABASE_URL = \"{{url}}\" }}\n\n[processes.web]\nargv = [\"web\"]\nneeds = [\"db\"]\n{rest}"
    )
}

#[test]
fn a_plain_postgres_service_parses() {
    let manifest = parse(&postgres("")).unwrap();
    assert_eq!(manifest.services["db"].kind, ServiceKind::Postgres);
    assert_eq!(
        manifest.backends().into_iter().collect::<Vec<_>>(),
        [Backend::Postgres]
    );
    assert_eq!(manifest.service_apps(), ["mxv-postgres", "mxv-provision"]);
}

#[test]
fn createdb_on_a_postgres_service_parses_and_is_off_when_missing() {
    assert!(!parse(&postgres("")).unwrap().services["db"].createdb);
    let manifest =
        parse("[service.db]\nkind = \"postgres\"\ncreatedb = true\n\n[service.audit]\nkind = \"postgres\"\ncreatedb = false\n").unwrap();
    assert!(manifest.services["db"].createdb);
    assert!(!manifest.services["audit"].createdb);
}

#[test]
fn createdb_on_a_redis_or_mysql_service_is_refused_with_its_line() {
    for (service, kind) in [("cache", "redis"), ("shop", "mysql"), ("store", "dynamodb")] {
        let (line, message) = invalid(&format!(
            "[service.{service}]\nkind = \"{kind}\"\ncreatedb = true\n"
        ));
        assert_eq!(line, Some(3), "{kind}");
        assert_eq!(
            message,
            format!(
                "the service `{service}` of kind {kind} declares `createdb`, and only a postgres service declares `createdb`"
            ),
            "{kind}"
        );
    }
    // A postgres service is admitted with the same line.
    parse("[service.db]\nkind = \"postgres\"\ncreatedb = true\n").unwrap();
}

#[test]
fn a_postgres_service_with_tables_is_refused_with_its_line() {
    let (line, message) =
        invalid("[service.db]\nkind = \"postgres\"\ntables.t = { hash = \"pk:S\" }\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("declares no resources"), "{message}");
}

#[test]
fn a_manifest_that_sets_a_pg_variable_is_refused() {
    let (line, message) = invalid(&postgres("env = { PGUSER = \"root\" }\n"));
    assert_eq!(line, Some(8));
    assert!(message.contains("PGUSER"), "{message}");
    let (line, message) =
        invalid("[service.db]\nkind = \"postgres\"\nenv = { PGHOST = \"{host_port}\" }\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("PGHOST"), "{message}");
}

#[test]
fn a_manifest_that_sets_database_url_is_admitted() {
    let manifest = parse(&postgres("env = { RAILS_ENV = \"development\" }\n")).unwrap();
    assert!(manifest.services["db"].env.contains_key("DATABASE_URL"));
    // A process that needs no postgres service may set libpq's variables.
    parse("[service.s]\nkind = \"s3\"\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"s\"]\nenv = { PGHOST = \"db\" }\n").unwrap();
}

#[test]
fn a_placeholder_that_the_kind_lacks_is_refused_with_its_line() {
    let (line, message) =
        invalid("[service.db]\nkind = \"postgres\"\nenv = { DB = \"{endpoint}\" }\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("`DB`"), "{message}");
    let (line, _) = invalid("[service.s]\nkind = \"s3\"\nenv = { S = \"{url}\" }\n");
    assert_eq!(line, Some(3));
}

#[test]
fn a_postgres_service_whose_group_role_would_pass_63_bytes_is_refused() {
    let long = "d".repeat(57);
    let (line, message) = invalid(&format!("[service.{long}]\nkind = \"postgres\"\n"));
    assert_eq!(line, Some(1));
    assert!(message.contains("56"), "{message}");
    let fits = "d".repeat(56);
    parse(&format!("[service.{fits}]\nkind = \"postgres\"\n")).unwrap();
}

#[test]
fn a_process_whose_role_postgres_would_refuse_or_cut_is_refused() {
    let reserved = postgres("").replace("[processes.web]", "[processes.pg_web]");
    let (line, message) = invalid(&reserved);
    assert_eq!(line, Some(7));
    assert!(message.contains("pg_"), "{message}");
    let long = postgres("").replace(
        "[processes.web]",
        &format!("[processes.{}]", "w".repeat(64)),
    );
    let (_, message) = invalid(&long);
    assert!(message.contains("63"), "{message}");
}

#[test]
fn a_process_named_public_or_none_that_needs_postgres_is_refused_with_its_line() {
    for name in ["public", "none"] {
        let reserved = postgres("").replace("[processes.web]", &format!("[processes.{name}]"));
        let (line, message) = invalid(&reserved);
        assert_eq!(line, Some(7), "{name}");
        assert!(message.contains(name), "{message}");
        assert!(message.contains("reserves"), "{message}");
    }
}

#[test]
fn a_process_whose_name_only_resembles_a_reserved_role_may_need_postgres() {
    for name in ["publicity", "none-web", "current_user"] {
        let admitted = postgres("").replace("[processes.web]", &format!("[processes.{name}]"));
        parse(&admitted).unwrap_or_else(|error| panic!("{name}: {error:?}"));
    }
    // A process that needs no postgres service logs in as no role.
    parse("[processes.public]\nargv = [\"public\"]\n").unwrap();
}

#[test]
fn a_postgres_service_named_like_a_database_of_every_cluster_is_refused_with_its_line() {
    for name in ["postgres", "template0", "template1"] {
        let (line, message) = invalid(&format!("[service.{name}]\nkind = \"postgres\"\n"));
        assert_eq!(line, Some(1), "{name}");
        assert!(message.contains(name), "{message}");
    }
}

#[test]
fn a_postgres_service_whose_name_only_resembles_a_cluster_database_and_another_kind_named_postgres_are_admitted()
 {
    for name in ["postgres2", "template", "template2", "app"] {
        parse(&format!("[service.{name}]\nkind = \"postgres\"\n"))
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    }
    parse("[service.postgres]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\n").unwrap();
}

#[test]
fn a_task_named_like_a_reserved_role_may_need_postgres_because_every_task_logs_in_as_mxv_task() {
    parse(&postgres(
        "\n[tasks.pg_prepare]\nargv = [\"prepare\"]\nneeds = [\"db\"]\n",
    ))
    .unwrap();
}

#[test]
fn two_postgres_services_that_bind_one_variable_to_their_url_clash() {
    let error = parse(
        "[service.a]\nkind = \"postgres\"\nenv = { DATABASE_URL = \"{url}\" }\n\n[service.b]\nkind = \"postgres\"\nenv = { DATABASE_URL = \"{url}\" }\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"a\", \"b\"]\n",
    )
    .unwrap_err();
    assert!(
        matches!(&error.problem, ManifestProblem::ServiceClash { name, .. } if name == "DATABASE_URL"),
        "{error}"
    );
}

#[test]
fn a_plain_redis_service_parses() {
    let manifest =
        parse("[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n").unwrap();
    assert_eq!(manifest.services["cache"].kind, ServiceKind::Redis);
    assert_eq!(manifest.ledger_ports(), ["mxv-redis"]);
    assert_eq!(manifest.service_apps(), ["mxv-redis", "mxv-provision"]);
}

#[test]
fn a_redis_service_with_tables_is_refused_with_its_line() {
    let (line, message) =
        invalid("[service.cache]\nkind = \"redis\"\ntables.t = { hash = \"pk:S\" }\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("declares no resources"), "{message}");
}

#[test]
fn a_plain_smtp_service_parses_and_takes_two_ports() {
    let manifest = parse(
        "[service.mail]\nkind = \"smtp\"\nenv = { SMTP_URL = \"{url}\", MAIL_INBOX = \"{inbox_url}\" }\n",
    )
    .unwrap();
    assert_eq!(manifest.services["mail"].kind, ServiceKind::Smtp);
    assert_eq!(manifest.ledger_ports(), ["mxv-smtp", "mxv-smtp-http"]);
    assert_eq!(manifest.service_apps(), ["mxv-smtp", "mxv-provision"]);
}

#[test]
fn an_smtp_service_with_queues_is_refused_with_its_line() {
    let (line, message) = invalid("[service.mail]\nkind = \"smtp\"\nqueues.q = {}\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("declares no resources"), "{message}");
}

#[test]
fn a_plain_ses_service_parses() {
    let manifest =
        parse("[service.mail]\nkind = \"ses\"\nenv = { SES_URL = \"{endpoint}\" }\n").unwrap();
    assert_eq!(manifest.services["mail"].kind, ServiceKind::Ses);
    assert_eq!(manifest.ledger_ports(), ["mxv-aws"]);
    assert_eq!(manifest.service_apps(), ["mxv-aws", "mxv-provision"]);
}

#[test]
fn a_ses_service_with_buckets_is_refused_with_its_line() {
    let (line, message) = invalid("[service.mail]\nkind = \"ses\"\nbuckets = [\"b\"]\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("declares no resources"), "{message}");
}

#[test]
fn a_process_that_needs_ses_gets_both_ses_endpoints_on_the_mxv_aws_port() {
    let manifest = parse(
        "[service.mail]\nkind = \"ses\"\n\n[processes.worker]\nargv = [\"worker\"]\nneeds = [\"mail\"]\n",
    )
    .unwrap();
    let ports = BTreeMap::from([("mxv-aws".to_owned(), 41_001)]);
    let login = crate::service::Login::of("worker", None);
    let worker = manifest.service_variables(&manifest.processes["worker"], &ports, &login);
    assert_eq!(worker["AWS_ENDPOINT_URL_SES"], "http://127.0.0.1:41001");
    assert_eq!(worker["AWS_ENDPOINT_URL_SESV2"], "http://127.0.0.1:41001");
    assert_eq!(worker["AWS_ACCESS_KEY_ID"], "test");
}

#[test]
fn a_plain_sts_service_parses() {
    let manifest =
        parse("[service.tokens]\nkind = \"sts\"\nenv = { STS_URL = \"{endpoint}\" }\n").unwrap();
    assert_eq!(manifest.services["tokens"].kind, ServiceKind::Sts);
    assert_eq!(manifest.ledger_ports(), ["mxv-aws"]);
    assert_eq!(manifest.service_apps(), ["mxv-aws", "mxv-provision"]);
}

#[test]
fn an_sts_service_with_the_resource_key_of_another_kind_is_refused_with_its_line() {
    for resources in [
        "tables.t = { hash = \"pk:S\" }",
        "buckets = [\"b\"]",
        "queues.q = {}",
        "keys = [\"k\"]",
    ] {
        let (line, message) = invalid(&format!("[service.tokens]\nkind = \"sts\"\n{resources}\n"));
        assert_eq!(line, Some(3), "{resources}");
        assert!(
            message.ends_with("a sts service declares only `roles`"),
            "{message}"
        );
    }
}

const ORDERS: &str = r#"version = 1

[service.identity]
kind = "sts"
roles.orders-account = {}
env = { ORDERS_ROLE_ARN = "{role_arn.orders-account}" }

[processes.server]
argv = ["bin/orders-server"]
needs = ["identity"]

[processes.web]
argv = ["bin/orders-web"]
"#;

#[test]
fn only_a_process_that_needs_the_sts_service_receives_the_arn_of_its_declared_role() {
    let manifest = parse(ORDERS).unwrap();
    let roles: Vec<&String> = manifest.services["identity"].roles.iter().collect();
    assert_eq!(roles, ["orders-account"]);
    let ports = BTreeMap::from([("mxv-aws".to_owned(), 41_001)]);
    let variables = |name: &str| {
        let login = crate::service::Login::of(name, None);
        manifest.service_variables(&manifest.processes[name], &ports, &login)
    };
    assert_eq!(
        variables("server")["ORDERS_ROLE_ARN"],
        "arn:aws:iam::000000000000:role/orders-account"
    );
    assert!(variables("web").is_empty());
}

#[test]
fn a_role_name_holds_1_to_64_letters_digits_hyphens_and_underscores() {
    let named = |name: &str| ORDERS.replace("roles.orders-account", &format!("roles.\"{name}\""));
    let longest = "r".repeat(64);
    for name in ["r", "Orders_account-2", longest.as_str()] {
        let text = named(name).replace("role_arn.orders-account", &format!("role_arn.{name}"));
        assert!(
            parse(&text).unwrap().services["identity"]
                .roles
                .contains(name)
        );
    }
    let too_long = "r".repeat(65);
    for name in [
        "",
        "a/b",
        "a&b",
        "a b",
        "a.b",
        "r\u{f4}le",
        too_long.as_str(),
    ] {
        let (line, message) = invalid(&named(name));
        assert_eq!(line, Some(5), "{name}");
        assert!(
            message.starts_with("the role ")
                && message.ends_with(
                    " of the service `identity` is not a role name, which holds 1 to 64 letters, digits, '-' and '_'"
                ),
            "{message}"
        );
    }
}

#[test]
fn roles_in_a_service_of_another_kind_are_refused_with_their_line() {
    for kind in ServiceKind::ALL {
        if kind == ServiceKind::Sts {
            continue;
        }
        let (line, message) = invalid(&format!(
            "[service.files]\nkind = \"{kind}\"\nroles.orders-account = {{}}\n"
        ));
        assert_eq!(line, Some(3), "{kind}");
        let declares = kind
            .resources_key()
            .map_or_else(|| "no resources".to_owned(), |key| format!("only `{key}`"));
        assert_eq!(
            message,
            format!(
                "the service `files` of kind {kind} declares `roles`, and a {kind} service declares {declares}"
            )
        );
    }
}

#[test]
fn only_a_process_that_needs_sts_gets_the_sts_endpoint_on_the_mxv_aws_port() {
    let manifest = parse(
        "[service.tokens]\nkind = \"sts\"\n\n[service.files]\nkind = \"s3\"\n\n[processes.assumes]\nargv = [\"assumes\"]\nneeds = [\"tokens\"]\n\n[processes.stores]\nargv = [\"stores\"]\nneeds = [\"files\"]\n",
    )
    .unwrap();
    let ports = BTreeMap::from([("mxv-aws".to_owned(), 41_001)]);
    let variables = |name: &str| {
        let login = crate::service::Login::of(name, None);
        manifest.service_variables(&manifest.processes[name], &ports, &login)
    };
    let assumes = variables("assumes");
    assert_eq!(assumes["AWS_ENDPOINT_URL_STS"], "http://127.0.0.1:41001");
    assert_eq!(assumes["AWS_ACCESS_KEY_ID"], "test");
    let stores = variables("stores");
    assert_eq!(stores["AWS_ENDPOINT_URL_S3"], "http://127.0.0.1:41001");
    assert!(!stores.contains_key("AWS_ENDPOINT_URL_STS"), "{stores:?}");
    assert_eq!(stores["AWS_ENDPOINT_URL"], "http://127.0.0.1:9");
}

#[test]
fn an_inbox_url_outside_an_smtp_service_is_refused_with_its_line() {
    let (line, message) =
        invalid("[service.cache]\nkind = \"redis\"\nenv = { INBOX = \"{inbox_url}\" }\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("`INBOX`"), "{message}");
    let (line, _) =
        invalid("[service.db]\nkind = \"postgres\"\nenv = { INBOX = \"{inbox_url}\" }\n");
    assert_eq!(line, Some(3));
}

#[test]
fn two_smtp_services_that_bind_one_variable_to_their_url_share_the_inbox_and_do_not_clash() {
    let manifest = parse(
        "[service.a]\nkind = \"smtp\"\nenv = { SMTP_URL = \"{url}\", INBOX = \"{inbox_url}\" }\n\n[service.b]\nkind = \"smtp\"\nenv = { SMTP_URL = \"{url}\", INBOX = \"{inbox_url}\" }\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"a\", \"b\"]\n",
    )
    .unwrap();
    assert_eq!(manifest.processes["w"].needs, ["a", "b"]);
}

#[test]
fn two_redis_services_that_bind_one_variable_to_their_url_clash() {
    let error = parse(
        "[service.a]\nkind = \"redis\"\nenv = { REDIS_URL = \"{url}\" }\n\n[service.b]\nkind = \"redis\"\nenv = { REDIS_URL = \"{url}\" }\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"a\", \"b\"]\n",
    )
    .unwrap_err();
    assert!(
        matches!(&error.problem, ManifestProblem::ServiceClash { name, .. } if name == "REDIS_URL"),
        "{error}"
    );
}

#[test]
fn a_process_that_needs_redis_and_smtp_gets_their_urls_and_no_aws_variables() {
    let manifest = parse(
        "[service.sessions]\nkind = \"redis\"\nenv = { SESSIONS_URL = \"{url}\" }\n\n[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n\n[service.mail]\nkind = \"smtp\"\nenv = { SMTP_URL = \"{url}\", MAIL_INBOX = \"{inbox_url}\", SMTP_PORT = \"{port}\" }\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"sessions\", \"mail\"]\n",
    )
    .unwrap();
    let ports = BTreeMap::from([
        ("mxv-redis".to_owned(), 41_010),
        ("mxv-smtp".to_owned(), 41_011),
        ("mxv-smtp-http".to_owned(), 41_012),
    ]);
    let login = crate::service::Login::of("w", None);
    let got = manifest.service_variables(&manifest.processes["w"], &ports, &login);
    let expected = [
        ("MAIL_INBOX", "http://127.0.0.1:41012"),
        ("SESSIONS_URL", "redis://127.0.0.1:41010/1"),
        ("SMTP_PORT", "41011"),
        ("SMTP_URL", "smtp://127.0.0.1:41011"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(got, BTreeMap::from(expected));
}

#[test]
fn the_listing_of_an_smtp_service_shows_its_url_and_inbox_url_whatever_its_env_binds() {
    let manifest = parse(
        "[service.mail]\nkind = \"smtp\"\n\n[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n",
    )
    .unwrap();
    let ports = BTreeMap::from([
        ("mxv-redis".to_owned(), 41_010),
        ("mxv-smtp".to_owned(), 41_011),
        ("mxv-smtp-http".to_owned(), 41_012),
    ]);
    let listing = manifest.service_listing(&ports);
    assert_eq!(
        listing["mail"],
        BTreeMap::from([
            (
                "{inbox_url}".to_owned(),
                "http://127.0.0.1:41012".to_owned()
            ),
            ("{url}".to_owned(), "smtp://127.0.0.1:41011".to_owned()),
        ])
    );
    assert_eq!(
        listing["cache"],
        BTreeMap::from([(
            "CACHE_URL".to_owned(),
            "redis://127.0.0.1:41010/0".to_owned()
        )])
    );
}

#[test]
fn a_service_without_a_kind_fails_as_invalid() {
    let error = parse("[service.x]\nbuckets = [\"abc\"]\n").unwrap_err();
    assert!(error.to_string().contains("kind"), "{error}");
}

#[test]
fn an_unknown_key_of_a_service_or_a_table_fails_and_names_the_key() {
    for (text, key) in [
        ("[service.x]\nkind = \"s3\"\nimage = \"y\"\n", "image"),
        (
            "[service.x]\nkind = \"dynamodb\"\ntables.t1x = { hash = \"pk:S\", sort = \"sk:S\" }\n",
            "sort",
        ),
        (
            "[service.x]\nkind = \"sqs\"\nqueues.q = { fifo = true }\n",
            "fifo",
        ),
        (
            "[service.x]\nkind = \"sts\"\nroles.r = { policy = \"p\" }\n",
            "policy",
        ),
    ] {
        let error = parse(text).unwrap_err();
        assert_eq!(
            error.problem,
            ManifestProblem::UnknownKey {
                key: Some(key.to_owned())
            },
            "{text}"
        );
    }
}

#[test]
fn a_resource_of_another_kind_fails_with_its_line() {
    let (line, message) =
        invalid("[service.mail]\nkind = \"s3\"\n\ntables.inbox = { hash = \"pk:S\" }\n");
    assert_eq!(line, Some(4));
    assert!(message.contains("declares only `buckets`"), "{message}");
}

#[test]
fn a_bad_key_attribute_and_an_attribute_with_two_types_fail_with_their_lines() {
    let (line, message) =
        invalid("[service.s]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk\" }\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("`<attribute>:<type>`"), "{message}");
    let (_, message) = invalid(
        "[service.s]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\", indexes.by-pk = { hash = \"pk:N\" } }\n",
    );
    assert!(message.contains("two types"), "{message}");
}

#[test]
fn resource_names_that_aws_refuses_fail_with_their_lines() {
    for text in [
        "[service.s]\nkind = \"dynamodb\"\ntables.ab = { hash = \"pk:S\" }\n",
        "[service.s]\nkind = \"s3\"\nbuckets = [\"Upper\"]\n",
        "[service.s]\nkind = \"sqs\"\nqueues.\"a.fifo\" = {}\n",
        "[service.s]\nkind = \"kms\"\nkeys = [\"aws/s3\"]\n",
    ] {
        let (line, _) = invalid(text);
        assert_eq!(line, Some(3), "{text}");
    }
}

#[test]
fn a_bucket_declared_twice_fails_as_invalid() {
    let (_, message) = invalid("[service.s]\nkind = \"s3\"\nbuckets = [\"abc\", \"abc\"]\n");
    assert!(message.contains("twice"), "{message}");
}

#[test]
fn a_visibility_timeout_over_twelve_hours_fails_with_its_line() {
    let (line, _) =
        invalid("[service.s]\nkind = \"sqs\"\nqueues.q = { visibility_timeout_seconds = 43201 }\n");
    assert_eq!(line, Some(3));
}

#[test]
fn a_placeholder_of_an_undeclared_resource_fails_with_its_line() {
    let (line, message) = invalid(
        "[service.s]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\nenv = { T = \"{table.other}\" }\n",
    );
    assert_eq!(line, Some(4));
    assert!(message.contains("`T` in the service `s`"), "{message}");
    assert!(!message.contains("other"), "{message}");
    let (_, message) =
        invalid("[service.s]\nkind = \"s3\"\nbuckets = [\"abc\"]\nenv = { T = \"{table.abc}\" }\n");
    assert!(message.contains("`T` in the service `s`"), "{message}");
}

#[test]
fn an_undeclared_placeholder_in_a_service_env_value_names_the_variable_and_service_without_any_part_of_the_value()
 {
    let (line, message) = invalid(
        "[service.acme]\nkind = \"dynamodb\"\nenv = { TOKEN = \"Bearer {table.SENTINEL3-fake-token}\" }\n",
    );

    assert_eq!(line, Some(3));
    assert_eq!(
        message,
        "the value of `TOKEN` in the service `acme` has a placeholder that names a resource the service does not declare, such as `{table.<name>}`, or one that its kind lacks, such as `{url}` in an AWS kind or `{endpoint}` in a native kind"
    );
    for leaked in ["Bearer", "SENTINEL3", "fake-token"] {
        assert!(!message.contains(leaked), "{leaked} in {message}");
    }
}

#[test]
fn a_brace_that_opens_no_placeholder_fails_with_its_line() {
    let (line, message) = invalid("[service.s]\nkind = \"s3\"\n\nenv = { T = \"{endpont}\" }\n");
    assert_eq!(line, Some(4));
    assert!(message.contains("`T` in the service `s`"), "{message}");
}

#[test]
fn a_stray_brace_in_a_service_env_value_names_the_variable_and_service_without_any_part_of_the_value()
 {
    let (line, message) = invalid(
        "[service.db]\nkind = \"dynamodb\"\nenv = { TOKEN = \"Bearer {SENTINEL-fake-secret-0042\" }\n",
    );

    assert_eq!(line, Some(3));
    assert_eq!(
        message,
        "the value of `TOKEN` in the service `db` has a brace that is not part of a placeholder such as `{endpoint}`, `{port}`, `{host_port}` or `{table.<name>}`; write `{{` or `}}` for a literal brace"
    );
    for leaked in ["Bearer", "SENTINEL", "fake-secret-0042"] {
        assert!(!message.contains(leaked), "{leaked} in {message}");
    }
}

#[test]
fn a_service_that_sets_an_aws_variable_or_path_fails_with_its_line() {
    for variable in ["AWS_REGION", "AWS_PROFILE", "PATH"] {
        let (line, message) = invalid(&format!(
            "[service.s]\nkind = \"s3\"\n\nenv = {{ {variable} = \"x\" }}\n"
        ));
        assert_eq!(line, Some(4), "{variable}");
        assert!(message.contains(variable), "{message}");
    }
}

#[test]
fn a_need_of_an_undeclared_service_or_one_named_twice_fails_with_its_line() {
    let (line, message) = invalid("[processes.w]\nargv = [\"w\"]\nneeds = [\"store\"]\n");
    assert_eq!(line, Some(3));
    assert!(message.contains("`store`"), "{message}");
    let (_, message) = invalid(
        "[service.store]\nkind = \"s3\"\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"store\", \"store\"]\n",
    );
    assert!(message.contains("twice"), "{message}");
}

#[test]
fn a_process_that_needs_a_service_and_sets_an_aws_variable_fails_with_its_line() {
    let (line, message) = invalid(
        "[service.store]\nkind = \"s3\"\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"store\"]\nenv = { AWS_PROFILE = \"prod\" }\n",
    );
    assert_eq!(line, Some(7));
    assert!(message.contains("AWS_PROFILE"), "{message}");
}

#[test]
fn a_process_without_needs_may_set_its_own_aws_variables() {
    parse("[processes.w]\nargv = [\"w\"]\nenv = { AWS_REGION = \"eu-west-1\" }\n").unwrap();
}

/// The kinds whose services give a process no `AWS_` variable.
const WITHOUT_AWS: [&str; 4] = ["postgres", "mysql", "redis", "smtp"];

/// The kinds whose services give a process the `AWS_` variables.
const WITH_AWS: [&str; 6] = ["dynamodb", "s3", "sqs", "kms", "ses", "sts"];

/// Returns a manifest with one service of each of `kinds`, named `my-` and
/// its kind, and the process or task `w` that needs them all and sets, or lists
/// as a secret, `variable`. The variable is on the last line.
fn needing(kinds: &[&str], task: bool, variable: &str) -> String {
    let services: String = kinds
        .iter()
        .map(|kind| format!("[service.my-{kind}]\nkind = \"{kind}\"\n"))
        .collect();
    let needs: Vec<String> = kinds.iter().map(|kind| format!("my-{kind}")).collect();
    let own = if task {
        format!("secrets = [\"{variable}\"]")
    } else {
        format!("env = {{ {variable} = \"eu-west-2\" }}")
    };
    let table = if task { "tasks" } else { "processes" };
    format!("{services}[{table}.w]\nargv = [\"w\"]\nneeds = {needs:?}\n{own}\n")
}

#[test]
fn the_kinds_that_give_aws_variables_and_those_that_give_none_are_every_kind() {
    let mut named: Vec<&str> = WITHOUT_AWS.iter().chain(&WITH_AWS).copied().collect();
    let mut all: Vec<&str> = ServiceKind::ALL.iter().map(|kind| kind.as_str()).collect();
    named.sort_unstable();
    all.sort_unstable();
    assert_eq!(named, all);
}

#[test]
fn a_process_or_task_that_needs_no_aws_kind_may_set_aws_region() {
    let alone = WITHOUT_AWS.iter().map(|kind| vec![*kind]);
    for kinds in alone.chain([vec!["postgres", "redis"], WITHOUT_AWS.to_vec()]) {
        let process = parse(&needing(&kinds, false, "AWS_REGION")).unwrap();
        assert!(
            process.processes["w"].env.contains_key("AWS_REGION"),
            "{kinds:?}"
        );
        let task = parse(&needing(&kinds, true, "AWS_REGION")).unwrap();
        let (_, task) = task.tasks.iter().next().unwrap();
        assert_eq!(task.secrets, ["AWS_REGION"], "{kinds:?}");
    }
}

#[test]
fn a_process_or_task_that_needs_an_aws_kind_may_not_set_aws_region() {
    for kind in WITH_AWS {
        for kinds in [vec![kind], vec!["postgres", kind], vec![kind, "postgres"]] {
            for (task, start) in [
                (false, "the process `w` sets `AWS_REGION`"),
                (true, "the task `w` lists the secret `AWS_REGION`"),
            ] {
                let text = needing(&kinds, task, "AWS_REGION");
                let (line, message) = invalid(&text);
                assert_eq!(line, Some(text.lines().count()), "{kinds:?}");
                let noun = if task { "task" } else { "process" };
                assert_eq!(
                    message,
                    format!(
                        "{start}, and mxv sets the region itself for the AWS services that the {noun} needs"
                    ),
                    "{kinds:?}"
                );
            }
        }
    }
}

#[test]
fn every_other_aws_variable_is_refused_beside_any_need() {
    for variable in [
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AWS_PROFILE",
        "AWS_DEFAULT_PROFILE",
        "AWS_CONFIG_FILE",
        "AWS_SHARED_CREDENTIALS_FILE",
        "AWS_ENDPOINT_URL",
        "AWS_ENDPOINT_URL_S3",
        "AWS_DEFAULT_REGION",
        "AWS_REGION_NAME",
        "AWS_",
    ] {
        for (task, noun, sets, may) in [
            (false, "process", "sets", "set"),
            (true, "task", "lists the secret", "list"),
        ] {
            let start = format!("the {noun} `w` {sets} `{variable}`, and ");
            for kind in WITHOUT_AWS {
                let (_, message) = invalid(&needing(&[kind], task, variable));
                assert_eq!(
                    message,
                    format!(
                        "{start}`AWS_REGION` is the only AWS_ variable that a {noun} may {may} when it needs only databases, a cache or mail"
                    ),
                    "{kind}"
                );
            }
            for kinds in [vec!["s3"], vec!["postgres", "s3"]] {
                let (_, message) = invalid(&needing(&kinds, task, variable));
                assert_eq!(
                    message,
                    format!(
                        "{start}a {noun} that needs a service receives only the AWS_ variables that mxv sets"
                    ),
                    "{kinds:?}"
                );
            }
        }
    }
}

#[test]
fn the_kind_of_a_joined_service_decides_whether_a_process_may_set_aws_region() {
    for (kind, accepted) in [("postgres", true), ("s3", false)] {
        let mut joined = Joined::default();
        joined.add(&parse(&format!("[service.other]\nkind = \"{kind}\"\n")).unwrap());
        for own in [
            "[processes.w]\nargv = [\"w\"]\nneeds = [\"other\"]\nenv = { AWS_REGION = \"eu-west-2\" }\n",
            "[tasks.w]\nargv = [\"w\"]\nneeds = [\"other\"]\nsecrets = [\"AWS_REGION\"]\n",
        ] {
            let result = Manifest::parse_joining(own, Path::new("/ws/mxv.toml"), &joined);
            assert_eq!(result.is_ok(), accepted, "{kind}: {result:?}");
        }
    }
}

#[test]
fn a_process_that_sets_a_variable_that_a_needed_service_binds_fails_with_its_line() {
    let (line, message) = invalid(
        "[service.store]\nkind = \"s3\"\nenv = { BUCKET = \"x\" }\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"store\"]\nenv = { BUCKET = \"y\" }\n",
    );
    assert_eq!(line, Some(8));
    assert!(message.contains("`store`"), "{message}");
}

#[test]
fn two_needed_services_that_bind_one_variable_differently_fail_with_a_service_clash() {
    let error = parse(
        "[service.a]\nkind = \"s3\"\nenv = { NAME = \"a\" }\n\n[service.b]\nkind = \"sqs\"\nenv = { NAME = \"b\" }\n\n[processes.w]\nargv = [\"w\"]\nneeds = [\"a\", \"b\"]\n",
    )
    .unwrap_err();
    assert_eq!(error.line, Some(11));
    assert!(
        matches!(&error.problem, ManifestProblem::ServiceClash { name, .. } if name == "NAME"),
        "{error}"
    );
}

#[test]
fn two_services_that_declare_one_table_differently_fail_with_a_service_clash() {
    let error = parse(
        "[service.a]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\n\n[service.b]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"id:N\" }\n",
    )
    .unwrap_err();
    assert_eq!(error.line, Some(5));
    assert!(
        matches!(&error.problem, ManifestProblem::ServiceClash { name, .. } if name == "inbox"),
        "{error}"
    );
}

#[test]
fn two_services_that_declare_one_table_alike_share_it() {
    let manifest = parse(
        "[service.a]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\n\n[service.b]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\n",
    )
    .unwrap();
    assert_eq!(manifest.services.len(), 2);
}

#[test]
fn a_unit_or_port_named_with_the_mxv_prefix_fails_with_its_line() {
    for text in [
        "ports = [\"mxv-aws\"]\n",
        "\n[processes.mxv-provision]\nargv = [\"x\"]\n",
        "\n[containers.mxv-db]\nimage = \"busybox:1.37.0\"\n",
    ] {
        let (_, message) = invalid(text);
        assert!(message.contains("`mxv-`"), "{message}");
    }
}

/// Returns the joined manifests of a checkout that declares the service
/// `store`, which binds `NAME` to `checkout`.
fn joined_store() -> Joined {
    let checkout =
        parse("[service.store]\nkind = \"dynamodb\"\nenv = { NAME = \"checkout\" }\n").unwrap();
    let mut joined = Joined::default();
    joined.add(&checkout);
    joined
}

#[test]
fn a_workspace_manifest_may_need_a_service_of_a_joined_manifest() {
    let manifest = Manifest::parse_joining(
        "[processes.w]\nargv = [\"w\"]\nneeds = [\"store\"]\n",
        Path::new("/ws/mxv.toml"),
        &joined_store(),
    )
    .unwrap();
    assert_eq!(manifest.processes["w"].needs, ["store"]);
}

#[test]
fn a_workspace_process_whose_needed_services_of_two_files_bind_one_variable_differently_fails() {
    let error = Manifest::parse_joining(
        "[service.mail]\nkind = \"s3\"\nenv = { NAME = \"workspace\" }\n\
         [processes.w]\nargv = [\"w\"]\nneeds = [\"store\", \"mail\"]\n",
        Path::new("/ws/mxv.toml"),
        &joined_store(),
    )
    .unwrap_err();
    assert!(
        matches!(&error.problem, ManifestProblem::ServiceClash { name, .. } if name == "NAME"),
        "{error}"
    );
    assert_eq!(error.line, Some(6));
}

#[test]
fn a_workspace_process_that_sets_a_variable_of_a_joined_service_it_needs_fails() {
    let error = Manifest::parse_joining(
        "[processes.w]\nargv = [\"w\"]\nenv = { NAME = \"own\" }\nneeds = [\"store\"]\n",
        Path::new("/ws/mxv.toml"),
        &joined_store(),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("which the service `store` that it needs also sets"),
        "{error}"
    );
}

#[test]
fn a_renamed_manifest_keeps_its_service_names_and_needs() {
    let manifest = parse(SERVICES).unwrap();
    let renamed = merged(&manifest, "app");
    assert_eq!(
        renamed.services.keys().collect::<Vec<_>>(),
        ["jobs", "keys", "mail", "store"]
    );
    assert_eq!(
        renamed.processes["app-worker"].needs,
        ["store", "mail", "jobs", "keys"]
    );
}

#[test]
fn a_misspelt_service_table_parses_with_a_warning_that_names_it() {
    let manifest = parse("[services.x]\nkind = \"s3\"\n").unwrap();
    assert!(
        manifest.warnings[0].contains("`service`"),
        "{:?}",
        manifest.warnings
    );
}

#[test]
fn every_placeholder_of_a_declared_resource_is_accepted() {
    let manifest = parse(SERVICES).unwrap();
    let placeholders: Vec<Placeholder> = manifest
        .services
        .values()
        .flat_map(|service| service.env.values())
        .flat_map(|value| value.placeholders().cloned().collect::<Vec<_>>())
        .collect();
    assert_eq!(placeholders.len(), 6);
}

/// Returns a manifest with the postgres service `db`, whose table ends with
/// `rest`.
fn extended(rest: &str) -> String {
    format!("[service.db]\nkind = \"postgres\"\n{rest}")
}

#[test]
fn extensions_on_a_postgres_service_parses_and_is_empty_when_missing() {
    for text in ["", "extensions = []\n"] {
        let manifest = parse(&extended(text)).unwrap();
        assert!(manifest.services["db"].extensions.is_empty());
    }
    let manifest = parse(&extended("extensions = [\"vector\"]\n")).unwrap();
    assert_eq!(
        manifest.services["db"].extensions,
        [Extension::Vector].into()
    );
}

#[test]
fn extensions_on_another_kind_is_refused_with_its_line() {
    for kind in ServiceKind::ALL {
        if kind == ServiceKind::Postgres {
            continue;
        }
        for names in ["", "\"vector\""] {
            let (line, message) = invalid(&format!(
                "[service.cache]\nkind = \"{kind}\"\nextensions = [{names}]\n"
            ));
            assert_eq!(line, Some(3), "{kind}");
            assert_eq!(
                message,
                format!(
                    "the service `cache` of kind {kind} declares `extensions`, and only a postgres service declares `extensions`"
                )
            );
        }
    }
}

#[test]
fn an_extension_off_the_list_is_refused_and_the_message_names_the_list() {
    for (name, shown) in [
        ("pgvector", "`pgvector`"),
        ("plpython3u", "`plpython3u`"),
        ("Vector", "(not quoted)"),
        ("vector ", "(not quoted)"),
        ("", "(not quoted)"),
        ("vector\\\"; DROP DATABASE db; --", "(not quoted)"),
        ("vector'\\nDROP DATABASE db;", "(not quoted)"),
    ] {
        let (line, message) = invalid(&format!(
            "[service.db]\nkind = \"postgres\"\nextensions = [\n\"vector\",\n\"{name}\"]\n"
        ));
        assert_eq!(line, Some(5), "{name}");
        assert_eq!(
            message,
            format!(
                "the postgres service `db` names the extension {shown}, and mxv creates only `vector`; an app creates an extension that PostgreSQL trusts, such as `pg_trgm` or `pgcrypto`, itself with `CREATE EXTENSION`, and needs no key for it"
            )
        );
    }
}

#[test]
fn an_extension_that_is_no_text_in_a_list_is_refused() {
    // A date is a table to serde, and a name may not come from one.
    for value in [
        "\"vector\"",
        "true",
        "{ vector = true }",
        "[1]",
        "[true]",
        "[1979-05-27]",
        "[[\"vector\"]]",
        "[{ vector = \"\" }]",
    ] {
        invalid(&extended(&format!("extensions = {value}\n")));
    }
}

#[test]
fn an_extension_named_twice_is_refused() {
    let (line, message) =
        invalid("[service.db]\nkind = \"postgres\"\nextensions = [\n\"vector\",\n\"vector\"]\n");
    assert_eq!(line, Some(5));
    assert_eq!(
        message,
        "the service `db` declares the extension `vector` twice"
    );
}

#[test]
fn the_schema_and_serde_name_each_extension_of_the_list_and_no_other() {
    let schema = <crate::ManifestFile as schemars::JsonSchema>::json_schema(
        &mut schemars::SchemaGenerator::default(),
    )
    .to_value();
    let listed = schema
        .pointer("/properties/service/additionalProperties/properties/extensions/items/enum")
        .unwrap();
    let names = Extension::ALL.map(Extension::as_str);
    assert_eq!(*listed, serde_json::json!(names));
    for name in names {
        let extension = Extension::parse(name).unwrap();
        assert_eq!(serde_json::to_value(extension).unwrap(), name);
    }
    for other in ["\"Vector\"", "\"plpython3u\"", "0", "null"] {
        assert!(serde_json::from_str::<Extension>(other).is_err(), "{other}");
    }
}

#[test]
fn collation_on_a_postgres_service_parses_and_is_none_when_missing() {
    let manifest = parse(&extended("")).unwrap();
    assert_eq!(manifest.services["db"].collation, None);
    let manifest = parse(&extended("collation = \"en_US.UTF-8\"\n")).unwrap();
    assert_eq!(manifest.services["db"].collation, Some(Collation::EnUsUtf8));
}

#[test]
fn collation_on_another_kind_is_refused_with_its_line() {
    for kind in ServiceKind::ALL {
        if kind == ServiceKind::Postgres {
            continue;
        }
        for name in ["en_US.UTF-8", "de_DE.UTF-8"] {
            let (line, message) = invalid(&format!(
                "[service.cache]\nkind = \"{kind}\"\ncollation = \"{name}\"\n"
            ));
            assert_eq!(line, Some(3), "{kind}");
            assert_eq!(
                message,
                format!(
                    "the service `cache` of kind {kind} declares `collation`, and only a postgres service declares `collation`"
                )
            );
        }
    }
}

#[test]
fn a_collation_off_the_list_is_refused_and_the_message_names_the_list() {
    for (name, shown) in [
        // The message leaves out a value that could be a pasted secret.
        ("de_DE.UTF-8", "(not quoted)"),
        ("en_US.utf8", "(not quoted)"),
        ("en-US-u-ka-shifted", "(not quoted)"),
        ("en_US.UTF-8 ", "(not quoted)"),
        ("", "(not quoted)"),
        ("x'; DROP DATABASE db; --", "(not quoted)"),
        ("c", "`c`"),
    ] {
        let (line, message) = invalid(&extended(&format!("collation = \"{name}\"\n")));
        assert_eq!(line, Some(3), "{name}");
        assert_eq!(
            message,
            format!(
                "the postgres service `db` names the collation {shown}, and mxv knows only `en_US.UTF-8`; without the key, the database sorts text by its bytes"
            )
        );
    }
}

#[test]
fn a_collation_that_is_no_text_is_refused() {
    // A date is a table to serde, and a name may not come from one.
    for value in [
        "true",
        "1",
        "1979-05-27",
        "[\"en_US.UTF-8\"]",
        "{ name = \"en_US.UTF-8\" }",
    ] {
        invalid(&extended(&format!("collation = {value}\n")));
    }
}

#[test]
fn the_schema_and_serde_name_each_collation_of_the_list_and_no_other() {
    let schema = <crate::ManifestFile as schemars::JsonSchema>::json_schema(
        &mut schemars::SchemaGenerator::default(),
    )
    .to_value();
    let listed = schema
        .pointer("/properties/service/additionalProperties/properties/collation/enum")
        .unwrap();
    let names = Collation::ALL.map(Collation::as_str);
    assert_eq!(*listed, serde_json::json!(names));
    for name in names {
        let collation = Collation::parse(name).unwrap();
        assert_eq!(serde_json::to_value(collation).unwrap(), name);
    }
    for other in ["\"en_US.utf8\"", "\"EnUsUtf8\"", "0", "null"] {
        assert!(serde_json::from_str::<Collation>(other).is_err(), "{other}");
    }
}
