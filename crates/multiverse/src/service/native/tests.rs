use std::collections::BTreeMap;

use secrecy::ExposeSecret;

use crate::disk::service_data::ServiceSecret;
use crate::service::{Login, Service, ServiceKind, ServiceValue, variables};

fn ports() -> BTreeMap<String, u16> {
    BTreeMap::from([
        ("mxv-postgres".to_owned(), 41_002),
        ("mxv-aws".to_owned(), 41_001),
        ("mxv-redis".to_owned(), 41_003),
        ("mxv-smtp".to_owned(), 41_004),
        ("mxv-smtp-http".to_owned(), 41_005),
    ])
}

/// Returns a service of `kind` whose `env` binds `variable` to `value`.
fn bound(kind: ServiceKind, variable: &str, value: &str) -> Service {
    let mut service = Service::new(kind);
    service
        .env
        .insert(variable.to_owned(), ServiceValue::parse(value).unwrap());
    service
}

/// Returns the services of a workspace, by name, which the redis indexes
/// count.
fn all(services: &[(&str, &Service)]) -> BTreeMap<String, Service> {
    services
        .iter()
        .map(|(name, service)| ((*name).to_owned(), (*service).clone()))
        .collect()
}

fn postgres(variable: &str) -> Service {
    let mut service = Service::new(ServiceKind::Postgres);
    service
        .env
        .insert(variable.to_owned(), ServiceValue::parse("{url}").unwrap());
    service
}

fn secret() -> ServiceSecret {
    ServiceSecret::from_bytes([3; 32])
}

#[test]
fn each_redis_service_gets_its_own_database_index_in_name_order() {
    let (sessions, cache) = (
        bound(ServiceKind::Redis, "SESSIONS_URL", "{url}"),
        bound(ServiceKind::Redis, "CACHE_URL", "{url}"),
    );
    let db = postgres("DATABASE_URL");
    let workspace = all(&[("sessions", &sessions), ("cache", &cache), ("db", &db)]);
    let (sessions_name, cache_name) = ("sessions".to_owned(), "cache".to_owned());
    let login = Login::of("web", None);
    let got = variables(
        [(&sessions_name, &sessions), (&cache_name, &cache)],
        &workspace,
        &ports(),
        &login,
    );
    assert_eq!(got["CACHE_URL"], "redis://127.0.0.1:41003/0");
    assert_eq!(got["SESSIONS_URL"], "redis://127.0.0.1:41003/1");
    assert!(
        got.keys().all(|variable| !variable.starts_with("AWS_")),
        "{got:?}"
    );
}

#[test]
fn an_smtp_service_gives_its_smtp_url_and_its_inbox_url() {
    let mail = bound(ServiceKind::Smtp, "MAIL", "{url} {inbox_url} {port}");
    let workspace = all(&[("mail", &mail)]);
    let name = "mail".to_owned();
    let got = variables(
        [(&name, &mail)],
        &workspace,
        &ports(),
        &Login::of("web", None),
    );
    assert_eq!(
        got,
        BTreeMap::from([(
            "MAIL".to_owned(),
            "smtp://127.0.0.1:41004 http://127.0.0.1:41005 41004".to_owned()
        )])
    );
    let unported = variables(
        [(&name, &mail)],
        &workspace,
        &BTreeMap::new(),
        &Login::listed(),
    );
    assert_eq!(
        unported["MAIL"],
        "smtp://127.0.0.1:<port> http://127.0.0.1:<port> <port>"
    );
}

#[test]
fn a_process_that_needs_one_postgres_service_gets_its_url_and_libpqs_variables() {
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let secret = secret();
    let login = Login::of("web", Some(&secret));
    let password = secret.password("web");
    let got = variables([(&name, &db)], &all(&[("db", &db)]), &ports(), &login);
    let url = format!(
        "postgres://web:{}@127.0.0.1:41002/db",
        password.expose_secret()
    );
    let expected: BTreeMap<String, String> = [
        ("DATABASE_URL", url.as_str()),
        ("PGDATABASE", "db"),
        ("PGHOST", "127.0.0.1"),
        ("PGPASSWORD", password.expose_secret()),
        ("PGPORT", "41002"),
        ("PGUSER", "web"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    assert_eq!(got, expected);
}

#[test]
fn a_process_that_needs_only_postgres_gets_no_aws_variables() {
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let got = variables(
        [(&name, &db)],
        &all(&[("db", &db)]),
        &ports(),
        &Login::of("web", None),
    );
    assert!(
        got.keys().all(|variable| !variable.starts_with("AWS_")),
        "{got:?}"
    );
}

#[test]
fn a_process_that_needs_s3_gets_them() {
    let db = postgres("DATABASE_URL");
    let files = Service::new(ServiceKind::S3);
    let (db_name, files_name) = ("db".to_owned(), "files".to_owned());
    let got = variables(
        [(&db_name, &db), (&files_name, &files)],
        &all(&[("db", &db), ("files", &files)]),
        &ports(),
        &Login::of("web", None),
    );
    assert_eq!(got["AWS_ENDPOINT_URL_S3"], "http://127.0.0.1:41001");
    assert_eq!(got["AWS_ACCESS_KEY_ID"], "test");
    assert_eq!(got["PGDATABASE"], "db");
}

#[test]
fn a_process_that_needs_two_postgres_services_gets_each_url_and_no_libpq_variables() {
    let (main, audit) = (postgres("DATABASE_URL"), postgres("AUDIT_URL"));
    let (main_name, audit_name) = ("main".to_owned(), "audit".to_owned());
    let got = variables(
        [(&main_name, &main), (&audit_name, &audit)],
        &all(&[("main", &main), ("audit", &audit)]),
        &ports(),
        &Login::of("web", None),
    );
    assert_eq!(
        got.keys().map(String::as_str).collect::<Vec<_>>(),
        ["AUDIT_URL", "DATABASE_URL"]
    );
    assert!(got["DATABASE_URL"].ends_with("/main"));
    assert!(got["AUDIT_URL"].ends_with("/audit"));
}

#[test]
fn without_a_secret_the_password_renders_as_a_placeholder() {
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let got = variables(
        [(&name, &db)],
        &all(&[("db", &db)]),
        &BTreeMap::new(),
        &Login::listed(),
    );
    assert_eq!(
        got["DATABASE_URL"],
        "postgres://<role>:<password>@127.0.0.1:<port>/db"
    );
    assert_eq!(got["PGPASSWORD"], "<password>");
}

#[test]
fn two_roles_get_different_passwords_and_one_role_the_same_each_time() {
    let secret = secret();
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let url = |role: &str| {
        variables(
            [(&name, &db)],
            &all(&[("db", &db)]),
            &ports(),
            &Login::of(role, Some(&secret)),
        )["DATABASE_URL"]
            .clone()
    };
    assert_eq!(url("web"), url("web"));
    assert_ne!(url("web"), url("worker"));
}

#[test]
fn the_database_placeholder_and_pgdatabase_carry_the_prefixed_name() {
    let db = bound(ServiceKind::Postgres, "DB_NAME", "{database}");
    let workspace = all(&[("api-db", &db)]);
    let name = "api-db".to_owned();
    let got = variables(
        [(&name, &db)],
        &workspace,
        &ports(),
        &Login::of("api-web", Some(&secret())),
    );
    assert_eq!(got["DB_NAME"], "api-db");
    assert_eq!(got["PGDATABASE"], "api-db");
}

#[test]
fn only_a_postgres_service_declares_the_database_placeholder() {
    let placeholder = crate::service::Placeholder::Database;
    assert!(Service::new(ServiceKind::Postgres).declares(&placeholder));
    assert!(!Service::new(ServiceKind::Redis).declares(&placeholder));
    assert_eq!(placeholder.text(), "{database}");
}
