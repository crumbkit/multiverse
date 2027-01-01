use crate::host_binary::HostServer;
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
        assert_eq!(kind.endpoint_variables(), row.endpoint_variables, "{kind}");
        assert_eq!(kind.resources_key(), row.resources_key, "{kind}");
        assert_eq!(kind.http_port(), row.http_port, "{kind}");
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
                row.endpoint_variables,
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
                Backend::Rustack,
                "mxv-aws",
                &["AWS_ENDPOINT_URL_DYNAMODB"][..],
                Some("tables"),
            ),
            (
                "s3",
                Family::Aws,
                Backend::Rustack,
                "mxv-aws",
                &["AWS_ENDPOINT_URL_S3"][..],
                Some("buckets"),
            ),
            (
                "sqs",
                Family::Aws,
                Backend::Rustack,
                "mxv-aws",
                &["AWS_ENDPOINT_URL_SQS"][..],
                Some("queues"),
            ),
            (
                "kms",
                Family::Aws,
                Backend::Rustack,
                "mxv-aws",
                &["AWS_ENDPOINT_URL_KMS"][..],
                Some("keys"),
            ),
            (
                "ses",
                Family::Aws,
                Backend::Rustack,
                "mxv-aws",
                &["AWS_ENDPOINT_URL_SES", "AWS_ENDPOINT_URL_SESV2"][..],
                None,
            ),
            (
                "sts",
                Family::Aws,
                Backend::Rustack,
                "mxv-aws",
                &["AWS_ENDPOINT_URL_STS"][..],
                Some("roles"),
            ),
            (
                "postgres",
                Family::Native,
                Backend::Postgres,
                "mxv-postgres",
                &[][..],
                None,
            ),
            (
                "redis",
                Family::Native,
                Backend::Redis,
                "mxv-redis",
                &[][..],
                None
            ),
            (
                "smtp",
                Family::Native,
                Backend::Smtp,
                "mxv-smtp",
                &[][..],
                None
            ),
            (
                "mysql",
                Family::Native,
                Backend::Mysql,
                "mxv-mysql",
                &[][..],
                None
            ),
        ]
    );
}

#[test]
fn postgres_redis_smtp_and_mysql_are_the_native_kinds_and_each_runs_in_its_own_host_app() {
    let native: Vec<ServiceKind> = ServiceKind::ALL
        .into_iter()
        .filter(|kind| kind.family() == Family::Native)
        .collect();
    assert_eq!(
        native,
        [
            ServiceKind::Postgres,
            ServiceKind::Redis,
            ServiceKind::Smtp,
            ServiceKind::Mysql
        ]
    );
    for (backend, app, server) in [
        (Backend::Postgres, "mxv-postgres", HostServer::Postgres),
        (Backend::Redis, "mxv-redis", HostServer::Redis),
        (Backend::Smtp, "mxv-smtp", HostServer::Mailpit),
        (Backend::Mysql, "mxv-mysql", HostServer::Mysql),
    ] {
        assert_eq!(backend.app(), app);
        assert_eq!(backend.server(), Some(server));
    }
    assert_eq!(Family::Aws.as_str(), "aws");
    assert_eq!(Family::Native.as_str(), "native");
}

#[test]
fn kind_postgres_parses() {
    assert_eq!(ServiceKind::parse("postgres"), Some(ServiceKind::Postgres));
}

#[test]
fn kind_redis_parses() {
    assert_eq!(ServiceKind::parse("redis"), Some(ServiceKind::Redis));
    assert_eq!(ServiceKind::parse("smtp"), Some(ServiceKind::Smtp));
}

#[test]
fn smtp_alone_serves_a_second_port_for_its_inbox() {
    let served: Vec<(ServiceKind, &str)> = ServiceKind::ALL
        .into_iter()
        .filter_map(|kind| Some((kind, kind.http_port()?)))
        .collect();
    assert_eq!(served, [(ServiceKind::Smtp, "mxv-smtp-http")]);
}

#[test]
fn each_kinds_name_parses_back_to_the_kind() {
    for kind in ServiceKind::ALL {
        assert_eq!(ServiceKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn a_name_no_row_holds_parses_to_none() {
    for name in ["memcached", "Redis", "mailpit", "Postgres", ""] {
        assert_eq!(ServiceKind::parse(name), None, "{name}");
    }
}

#[test]
fn dynamodb_s3_sqs_kms_ses_and_sts_share_the_host_app_mxv_aws_which_runs_the_hosts_rustack() {
    let served: Vec<ServiceKind> = ServiceKind::ALL
        .into_iter()
        .filter(|kind| kind.backend() == Backend::Rustack)
        .collect();
    assert_eq!(
        served,
        [
            ServiceKind::Dynamodb,
            ServiceKind::S3,
            ServiceKind::Sqs,
            ServiceKind::Kms,
            ServiceKind::Ses,
            ServiceKind::Sts
        ]
    );
    assert_eq!(Backend::Rustack.app(), "mxv-aws");
    assert_eq!(Backend::Rustack.server(), Some(HostServer::Rustack));
}

#[test]
fn kind_ses_parses() {
    assert_eq!(ServiceKind::parse("ses"), Some(ServiceKind::Ses));
}

#[test]
fn kind_sts_parses() {
    assert_eq!(ServiceKind::parse("sts"), Some(ServiceKind::Sts));
}
