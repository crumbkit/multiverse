use crate::service::kind::{Backend, Family, KINDS, ServiceKind};

#[test]
fn the_table_has_one_row_per_kind_in_the_order_the_manifest_documents_them() {
    let kinds: Vec<ServiceKind> = KINDS.iter().map(|row| row.kind).collect();
    assert_eq!(kinds, ServiceKind::ALL);
}

#[test]
fn each_kind_reads_its_facts_from_its_row() {
    for row in &KINDS {
        let kind = row.kind;
        assert_eq!(kind.as_str(), row.name, "{kind}");
        assert_eq!(kind.family(), row.family, "{kind}");
        assert_eq!(kind.backend(), row.backend, "{kind}");
        assert_eq!(kind.port(), row.port, "{kind}");
        assert_eq!(kind.endpoint_variable(), row.endpoint_variable, "{kind}");
        assert_eq!(kind.resources_key(), row.resources_key, "{kind}");
    }
}

#[test]
fn the_rows_keep_the_facts_each_kind_had_before_the_table() {
    let facts: Vec<_> = KINDS
        .iter()
        .map(|row| {
            (
                row.name,
                row.family,
                row.backend,
                row.port,
                row.endpoint_variable,
                row.resources_key,
            )
        })
        .collect();
    assert_eq!(
        facts,
        [
            (
                "dynamodb",
                Family::Aws,
                Backend::Services,
                "mxv-dynamodb",
                Some("AWS_ENDPOINT_URL_DYNAMODB"),
                Some("tables"),
            ),
            (
                "s3",
                Family::Aws,
                Backend::Aws,
                "mxv-aws",
                Some("AWS_ENDPOINT_URL_S3"),
                Some("buckets"),
            ),
            (
                "sqs",
                Family::Aws,
                Backend::Aws,
                "mxv-aws",
                Some("AWS_ENDPOINT_URL_SQS"),
                Some("queues"),
            ),
            (
                "kms",
                Family::Aws,
                Backend::Aws,
                "mxv-aws",
                Some("AWS_ENDPOINT_URL_KMS"),
                Some("keys"),
            ),
            (
                "postgres",
                Family::Native,
                Backend::Postgres,
                "mxv-postgres",
                None,
                None,
            ),
        ]
    );
}

#[test]
fn postgres_is_the_one_native_kind_and_runs_in_its_own_host_app() {
    let native: Vec<ServiceKind> = ServiceKind::ALL
        .into_iter()
        .filter(|kind| kind.family() == Family::Native)
        .collect();
    assert_eq!(native, [ServiceKind::Postgres]);
    assert_eq!(Backend::Postgres.app(), "mxv-postgres");
    assert!(!Backend::Postgres.is_container());
    assert_eq!(Family::Aws.as_str(), "aws");
    assert_eq!(Family::Native.as_str(), "native");
}

#[test]
fn kind_postgres_parses() {
    assert_eq!(ServiceKind::parse("postgres"), Some(ServiceKind::Postgres));
}

#[test]
fn each_kinds_name_parses_back_to_the_kind() {
    for kind in ServiceKind::ALL {
        assert_eq!(ServiceKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn a_name_no_row_holds_parses_to_none() {
    for name in ["memcached", "redis", "smtp", "Postgres", ""] {
        assert_eq!(ServiceKind::parse(name), None, "{name}");
    }
}
