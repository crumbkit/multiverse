//! Checks the resources that a service declares: its tables with their
//! indexes, its queues, its roles, and the names of its buckets and keys.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

use crate::manifest::{Errors, ManifestError};
use crate::name::quoted;
use crate::service::{
    Index, KeyAttribute, MOST_VISIBILITY_SECONDS, Queue, Table, is_queue_name, is_role_name,
    is_table_name,
};

/// One table as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawTable {
    /// The partition key, as `<attribute>:<type>`, with the type S, N or B,
    /// such as "pk:S".
    #[schemars(with = "String")]
    hash: Spanned<String>,
    /// The sort key, in the form of `hash`.
    #[schemars(with = "Option<String>")]
    range: Option<Spanned<String>>,
    /// The attribute that holds the time at which an item expires, 1 to 255
    /// bytes.
    #[schemars(with = "Option<String>")]
    ttl: Option<Spanned<String>>,
    /// The global secondary indexes, by name, under the name rule of
    /// `tables`.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, RawIndex>")]
    indexes: BTreeMap<Spanned<String>, RawIndex>,
}

/// One index as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RawIndex {
    /// The partition key, in the form of the table's `hash`. One attribute
    /// has one type.
    #[schemars(with = "String")]
    hash: Spanned<String>,
    /// The sort key, in the same form.
    #[schemars(with = "Option<String>")]
    range: Option<Spanned<String>>,
}

/// One queue as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawQueue {
    /// How long a received message stays hidden. The default is 30.
    #[schemars(with = "Option<u64>", range(min = 0, max = MOST_VISIBILITY_SECONDS))]
    visibility_timeout_seconds: Option<Spanned<u64>>,
}

/// One role as TOML holds it, which has no key.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawRole {}

/// Checks the names of a service's buckets or keys, which `valid` accepts
/// and `rule` describes, and returns them.
pub(super) fn names(
    errors: &Errors<'_>,
    service: &str,
    what: &str,
    raw: Option<&Spanned<Vec<Spanned<String>>>>,
    valid: fn(&str) -> bool,
    rule: &str,
) -> Result<BTreeSet<String>, ManifestError> {
    let mut names = BTreeSet::new();
    for name in raw.map(Spanned::get_ref).into_iter().flatten() {
        if !valid(name.get_ref()) {
            return Err(errors.invalid(
                &name.span(),
                format!(
                    "the {what} {} of the service {service_q} is not a {what} name, which holds {rule}",
                    quoted(name.get_ref()), service_q = quoted(service)
                ),
            ));
        }
        if !names.insert(name.get_ref().clone()) {
            return Err(errors.invalid(
                &name.span(),
                format!(
                    "the service {service_q} declares the {what} {} twice",
                    quoted(name.get_ref()),
                    service_q = quoted(service)
                ),
            ));
        }
    }
    Ok(names)
}

/// Returns the key attribute that `raw` writes, of the table or index
/// `owner` of the service `service`.
fn attribute(
    errors: &Errors<'_>,
    service: &str,
    owner: &str,
    raw: &Spanned<String>,
) -> Result<KeyAttribute, ManifestError> {
    KeyAttribute::parse(raw.get_ref()).ok_or_else(|| {
        errors.invalid(
            &raw.span(),
            format!(
                "the key {} of {owner_q} in the service {service_q} is not `<attribute>:<type>`, whose type is S, N or B, such as `pk:S`",
                quoted(raw.get_ref()), owner_q = quoted(owner), service_q = quoted(service)
            ),
        )
    })
}

/// Checks one raw table of the service `service` and returns it.
pub(super) fn check_table(
    errors: &Errors<'_>,
    service: &str,
    name: &Spanned<String>,
    raw: &RawTable,
) -> Result<Table, ManifestError> {
    let table = name.get_ref();
    if !is_table_name(table) {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the table {table_q} of the service {service_q} is not a table name, which holds 3 to 255 letters, digits, '_', '-' and '.'",
            table_q = quoted(table), service_q = quoted(service)
            ),
        ));
    }
    let mut types: BTreeMap<String, crate::service::AttributeType> = BTreeMap::new();
    let mut typed = |key: KeyAttribute, span: &Spanned<String>| match types
        .insert(key.name.clone(), key.kind)
    {
        Some(other) if other != key.kind => Err(errors.invalid(
            &span.span(),
            format!(
                "the table {table_q} of the service {service_q} gives the attribute {} two types",
                quoted(&key.name),
                table_q = quoted(table),
                service_q = quoted(service)
            ),
        )),
        _ => Ok(key),
    };
    let hash = typed(attribute(errors, service, table, &raw.hash)?, &raw.hash)?;
    let range = match &raw.range {
        Some(range) => Some(typed(attribute(errors, service, table, range)?, range)?),
        None => None,
    };
    let mut indexes = BTreeMap::new();
    for (index, raw_index) in &raw.indexes {
        if !is_table_name(index.get_ref()) {
            return Err(errors.invalid(
                &index.span(),
                format!(
                    "the index {} of the table {table_q} is not an index name, which holds 3 to 255 letters, digits, '_', '-' and '.'",
                    quoted(index.get_ref()), table_q = quoted(table)
                ),
            ));
        }
        let hash = typed(
            attribute(errors, service, index.get_ref(), &raw_index.hash)?,
            &raw_index.hash,
        )?;
        let range = match &raw_index.range {
            Some(range) => Some(typed(
                attribute(errors, service, index.get_ref(), range)?,
                range,
            )?),
            None => None,
        };
        indexes.insert(index.get_ref().clone(), Index { hash, range });
    }
    let ttl = match &raw.ttl {
        Some(ttl) if ttl.get_ref().is_empty() || ttl.get_ref().len() > 255 => {
            return Err(errors.invalid(
                &ttl.span(),
                format!(
                    "the ttl attribute of the table {table_q} holds 1 to 255 bytes",
                    table_q = quoted(table)
                ),
            ));
        }
        Some(ttl) => Some(ttl.get_ref().clone()),
        None => None,
    };
    Ok(Table {
        hash,
        range,
        ttl,
        indexes,
    })
}

/// Checks one raw queue of the service `service` and returns it.
pub(super) fn check_queue(
    errors: &Errors<'_>,
    service: &str,
    name: &Spanned<String>,
    raw: &RawQueue,
) -> Result<Queue, ManifestError> {
    if !is_queue_name(name.get_ref()) {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the queue {} of the service {service_q} is not a queue name, which holds 1 to 80 letters, digits, '-' and '_'",
                quoted(name.get_ref()), service_q = quoted(service)
            ),
        ));
    }
    let visibility_timeout_seconds = match &raw.visibility_timeout_seconds {
        Some(seconds) => Some(
            u32::try_from(*seconds.get_ref())
                .ok()
                .filter(|seconds| *seconds <= MOST_VISIBILITY_SECONDS)
                .ok_or_else(|| {
                    errors.invalid(
                        &seconds.span(),
                        format!(
                            "visibility_timeout_seconds of the queue {} is not between 0 and {MOST_VISIBILITY_SECONDS}",
                            quoted(name.get_ref())
                        ),
                    )
                })?,
        ),
        None => None,
    };
    Ok(Queue {
        visibility_timeout_seconds,
    })
}

/// Checks the name of one role of the service `service` and returns it.
pub(super) fn check_role(
    errors: &Errors<'_>,
    service: &str,
    name: &Spanned<String>,
) -> Result<String, ManifestError> {
    if !is_role_name(name.get_ref()) {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the role {} of the service {service_q} is not a role name, which holds 1 to 64 letters, digits, '-' and '_'",
                quoted(name.get_ref()), service_q = quoted(service)
            ),
        ));
    }
    Ok(name.get_ref().clone())
}
