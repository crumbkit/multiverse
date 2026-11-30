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
                "AWS_ENDPOINT_URL_DYNAMODB",
                "tables",
            ),
            (
                "s3",
                Family::Aws,
                Backend::Aws,
                "mxv-aws",
                "AWS_ENDPOINT_URL_S3",
                "buckets",
            ),
            (
                "sqs",
                Family::Aws,
                Backend::Aws,
                "mxv-aws",
                "AWS_ENDPOINT_URL_SQS",
                "queues",
            ),
            (
                "kms",
                Family::Aws,
                Backend::Aws,
                "mxv-aws",
                "AWS_ENDPOINT_URL_KMS",
                "keys",
            ),
        ]
    );
}

#[test]
fn every_kind_today_is_in_the_aws_family() {
    for kind in ServiceKind::ALL {
        assert_eq!(kind.family(), Family::Aws, "{kind}");
    }
    assert_eq!(Family::Aws.as_str(), "aws");
    assert_eq!(Family::Native.as_str(), "native");
}

#[test]
fn each_kinds_name_parses_back_to_the_kind() {
    for kind in ServiceKind::ALL {
        assert_eq!(ServiceKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn a_name_no_row_holds_parses_to_none() {
    for name in ["redis", "postgres", "smtp", "DynamoDB", ""] {
        assert_eq!(ServiceKind::parse(name), None, "{name}");
    }
}
