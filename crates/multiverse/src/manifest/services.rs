//! The `[service.<name>]` tables of a manifest and the `needs` of its
//! processes, as [`crate::service`] describes them.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

use super::process::check_variable;
use super::{Errors, Manifest, ManifestError, ManifestProblem, Process};
use crate::name::{is_unit_name, quoted};
use crate::phase_plan::PHASE_SETS;
use crate::service::native::postgres;
use crate::service::{
    AWS_PREFIX, Index, KeyAttribute, MOST_VISIBILITY_SECONDS, Queue, Service, ServiceKind,
    ServiceValue, Table, check_bindings, check_resources, is_bucket_name, is_key_name,
    is_queue_name, is_table_name,
};

#[cfg(test)]
mod tests;

/// One service as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawService {
    /// The kind. An aws kind is a local stand-in for that AWS service.
    #[schemars(with = "String", extend("enum" = ServiceKind::ALL.map(ServiceKind::as_str)))]
    kind: Spanned<String>,
    /// The tables of a dynamodb service, by name: 3 to 255 letters, digits,
    /// '_', '-' and '.'. Only for dynamodb.
    #[schemars(with = "Option<BTreeMap<String, RawTable>>")]
    tables: Option<Spanned<BTreeMap<Spanned<String>, RawTable>>>,
    /// The buckets of an s3 service: 3 to 63 lowercase letters, digits, '-'
    /// and '.', starting and ending with a letter or digit, without '..'.
    /// Only for s3.
    #[schemars(with = "Option<Vec<String>>")]
    buckets: Option<Spanned<Vec<Spanned<String>>>>,
    /// The queues of an sqs service, by name: 1 to 80 letters, digits, '-'
    /// and '_'. An empty table declares a queue. Only for sqs.
    #[schemars(with = "Option<BTreeMap<String, RawQueue>>")]
    queues: Option<Spanned<BTreeMap<Spanned<String>, RawQueue>>>,
    /// The keys of a kms service: 1 to 250 letters, digits, '/', '_' and
    /// '-', not starting with "aws/". Only for kms.
    #[schemars(with = "Option<Vec<String>>")]
    keys: Option<Spanned<Vec<Spanned<String>>>>,
    /// Whether the service's role may create databases. The default is
    /// false. Only for postgres.
    #[schemars(with = "Option<bool>")]
    createdb: Option<Spanned<bool>>,
    /// Variables that each process or task that needs the service receives.
    /// A value may hold `{port}` and `{host_port}`; for dynamodb, s3, sqs,
    /// kms and ses `{endpoint}`; for the other kinds `{url}`; for postgres
    /// and mysql `{database}`; for smtp `{inbox_url}`; and for a declared
    /// resource `{table.<name>}`, `{bucket.<name>}`, `{queue.<name>}`,
    /// `{queue_url.<name>}` or `{key.<name>}`. A literal brace is written
    /// twice. No variable starts with AWS_ or PG, or is PATH or HOME.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    env: BTreeMap<Spanned<String>, Spanned<String>>,
}

/// One table as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RawTable {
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
struct RawQueue {
    /// How long a received message stays hidden. The default is 30.
    #[schemars(with = "Option<u64>", range(min = 0, max = MOST_VISIBILITY_SECONDS))]
    visibility_timeout_seconds: Option<Spanned<u64>>,
}

/// Checks every service of `raw`, by name, and that no two declare one
/// resource differently, and returns them.
pub(super) fn check_services(
    errors: &Errors<'_>,
    raw: &BTreeMap<Spanned<String>, RawService>,
) -> Result<BTreeMap<String, Service>, ManifestError> {
    let mut services = BTreeMap::new();
    for (name, raw_service) in raw {
        services.insert(
            name.get_ref().clone(),
            check_service(errors, name, raw_service)?,
        );
    }
    check_resources(&services).map_err(|clash| {
        let span = raw
            .keys()
            .find(|name| name.get_ref() == &clash.second)
            .map(Spanned::span);
        errors.at(
            span.as_ref(),
            ManifestProblem::ServiceClash {
                name: clash.name.clone(),
                message: format!(
                    "the services {} and {} declare the {what} {} differently, and a workspace's backend holds one {what} of each name",
                    quoted(&clash.first),
                    quoted(&clash.second),
                    quoted(&clash.name),
                    what = clash.what
                ),
            },
        )
    })?;
    Ok(services)
}

/// Checks one raw service and returns it.
fn check_service(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    raw: &RawService,
) -> Result<Service, ManifestError> {
    let service = name.get_ref();
    if !is_unit_name(service) {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "{service_q} is not a service name, which holds 1 to 64 letters, digits, '-' and '_'",
            service_q = quoted(service)
            ),
        ));
    }
    let kind = ServiceKind::parse(raw.kind.get_ref()).ok_or_else(|| {
        let kinds: Vec<&str> = ServiceKind::ALL.iter().map(|kind| kind.as_str()).collect();
        errors.invalid(
            &raw.kind.span(),
            format!(
                "the kind {} of the service {service_q} is not one of {}",
                quoted(raw.kind.get_ref()),
                kinds.join(", "),
                service_q = quoted(service)
            ),
        )
    })?;
    if kind == ServiceKind::Postgres && service.len() > postgres::most_service_bytes() {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the postgres service {service_q} has a name of more than {} bytes, which with its role's prefix would pass PostgreSQL's limit of {} bytes",
                postgres::most_service_bytes(),
                postgres::MOST_NAME_BYTES,
                service_q = quoted(service)
            ),
        ));
    }
    if kind == ServiceKind::Postgres && postgres::CLUSTER_DATABASES.contains(&service.as_str()) {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the postgres service {service_q} has the name of a database that every PostgreSQL cluster holds for itself; rename the service",
                service_q = quoted(service)
            ),
        ));
    }
    let present = [
        ("tables", raw.tables.as_ref().map(Spanned::span)),
        ("buckets", raw.buckets.as_ref().map(Spanned::span)),
        ("queues", raw.queues.as_ref().map(Spanned::span)),
        ("keys", raw.keys.as_ref().map(Spanned::span)),
    ];
    for (key, span) in present {
        if let Some(span) = span
            && Some(key) != kind.resources_key()
        {
            let declares = kind.resources_key().map_or_else(
                || "no resources".to_owned(),
                |own| format!("only {}", quoted(own)),
            );
            return Err(errors.invalid(
                &span,
                format!(
                    "the service {service_q} of kind {kind} declares {key_q}, and a {kind} service declares {declares}",
                    service_q = quoted(service), key_q = quoted(key)
                ),
            ));
        }
    }
    if let Some(createdb) = &raw.createdb
        && kind != ServiceKind::Postgres
    {
        return Err(errors.invalid(
            &createdb.span(),
            format!(
                "the service {service_q} of kind {kind} declares `createdb`, and only a postgres service declares `createdb`",
                service_q = quoted(service)
            ),
        ));
    }
    let mut checked = Service::new(kind);
    checked.createdb = raw
        .createdb
        .as_ref()
        .is_some_and(|createdb| *createdb.get_ref());
    if let Some(tables) = &raw.tables {
        for (table, raw_table) in tables.get_ref() {
            checked.tables.insert(
                table.get_ref().clone(),
                check_table(errors, service, table, raw_table)?,
            );
        }
    }
    checked.buckets = names(
        errors,
        service,
        "bucket",
        raw.buckets.as_ref(),
        is_bucket_name,
        "3 to 63 lowercase letters, digits, '-' and '.', starting and ending with a letter or a digit",
    )?;
    checked.keys = names(
        errors,
        service,
        "key",
        raw.keys.as_ref(),
        is_key_name,
        "1 to 250 letters, digits, '/', '_' and '-', not starting with 'aws/'",
    )?;
    if let Some(queues) = &raw.queues {
        for (queue, raw_queue) in queues.get_ref() {
            checked.queues.insert(
                queue.get_ref().clone(),
                check_queue(errors, service, queue, raw_queue)?,
            );
        }
    }
    checked.env = check_service_env(errors, service, &checked, &raw.env)?;
    Ok(checked)
}

/// Checks the names of a service's buckets or keys, which `valid` accepts
/// and `rule` describes, and returns them.
fn names(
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
fn check_table(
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
fn check_queue(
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

/// Checks the `env` of the service `service`, whose resources `checked`
/// holds: each variable's name, which may not be one that mxv or phase
/// sets, and each value's braces and the resources its placeholders name.
fn check_service_env(
    errors: &Errors<'_>,
    service: &str,
    checked: &Service,
    raw: &BTreeMap<Spanned<String>, Spanned<String>>,
) -> Result<BTreeMap<String, ServiceValue>, ManifestError> {
    let mut env = BTreeMap::new();
    for (variable, value) in raw {
        check_variable(errors, service, variable)?;
        let name = variable.get_ref();
        if name.starts_with(AWS_PREFIX)
            || name.starts_with(postgres::PG_PREFIX)
            || PHASE_SETS.contains(&name.as_str())
        {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the service {service_q} sets {name_q}, which mxv sets itself for every process that needs a service",
                service_q = quoted(service), name_q = quoted(name)
                ),
            ));
        }
        // The message names the variable and the service and no part of
        // the value, because a value can hold a secret.
        let parsed = ServiceValue::parse(value.get_ref()).map_err(|_| {
            errors.invalid(
                &value.span(),
                format!(
                    "the value of {name_q} in the service {service_q} has a brace that is not part of a placeholder such as `{{endpoint}}`, `{{port}}`, `{{host_port}}` or `{{table.<name>}}`; write `{{{{` or `}}}}` for a literal brace",
                name_q = quoted(name), service_q = quoted(service)
                ),
            )
        })?;
        // As above, the message quotes no part of the value, because a
        // placeholder's resource name can be a pasted secret.
        if parsed
            .placeholders()
            .any(|placeholder| !checked.declares(placeholder))
        {
            return Err(errors.invalid(
                &value.span(),
                format!(
                    "the value of {name_q} in the service {service_q} has a placeholder that names a resource the service does not declare, such as `{{table.<name>}}`, or one that its kind lacks, such as `{{url}}` in an AWS kind or `{{endpoint}}` in a native kind",
                name_q = quoted(name), service_q = quoted(service)
                ),
            ));
        }
        env.insert(name.clone(), parsed);
    }
    Ok(env)
}

/// Checks the `needs` of the process or task `process`: each names a
/// service of `services` or of `joined`, once, and no variable that the
/// process sets itself in `own` starts with `AWS_`, starts with `PG` when it
/// needs a postgres service, or is one that a needed service binds. Two
/// needed services may not bind one variable to different values. A
/// process, which `logs_in` marks, logs in to a postgres service as a role
/// of its own name, which PostgreSQL must neither keep for itself nor cut.
/// It returns the service names.
pub(super) fn check_needs(
    errors: &Errors<'_>,
    process: &str,
    raw: &[Spanned<String>],
    own: &[&Spanned<String>],
    services: &BTreeMap<String, Service>,
    joined: &BTreeMap<String, Service>,
    logs_in: bool,
) -> Result<Vec<String>, ManifestError> {
    let mut needs: Vec<String> = Vec::new();
    for service in raw {
        let name = service.get_ref();
        if !services.contains_key(name) && !joined.contains_key(name) {
            return Err(errors.invalid(
                &service.span(),
                format!(
                    "{process_q} needs the service {name_q}, which the manifest does not declare",
                    process_q = quoted(process),
                    name_q = quoted(name)
                ),
            ));
        }
        if needs.contains(name) {
            return Err(errors.invalid(
                &service.span(),
                format!(
                    "{process_q} needs the service {name_q} twice",
                    process_q = quoted(process),
                    name_q = quoted(name)
                ),
            ));
        }
        needs.push(name.clone());
    }
    let Some(first) = raw.first() else {
        return Ok(needs);
    };
    let needed: Vec<(&String, &Service)> = needs
        .iter()
        .filter_map(|name| {
            services
                .get_key_value(name)
                .or_else(|| joined.get_key_value(name))
        })
        .collect();
    let postgres_needed = needed
        .iter()
        .any(|(_, service)| service.kind == ServiceKind::Postgres);
    if postgres_needed && logs_in {
        check_role(errors, process, first)?;
    }
    for variable in own {
        let name = variable.get_ref();
        if postgres_needed && name.starts_with(postgres::PG_PREFIX) {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the process {process_q} sets {name_q}, and a process that needs a postgres service receives only the PG variables that mxv sets",
                    process_q = quoted(process), name_q = quoted(name)
                ),
            ));
        }
        if name.starts_with(AWS_PREFIX) {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the process {process_q} sets {name_q}, and a process that needs a service receives only the AWS_ variables that mxv sets",
                process_q = quoted(process), name_q = quoted(name)
                ),
            ));
        }
        if let Some((service, _)) = needed
            .iter()
            .find(|(_, service)| service.env.contains_key(name))
        {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the process {process_q} sets {name_q}, which the service {service_q} that it needs also sets",
                process_q = quoted(process), service_q = quoted(service), name_q = quoted(name)
                ),
            ));
        }
    }
    check_bindings(needed).map_err(|clash| {
        errors.at(
            Some(&first.span()),
            ManifestProblem::ServiceClash {
                name: clash.name.clone(),
                message: format!(
                    "{process_q} needs the services {} and {}, which set the variable {} to different values",
                    quoted(&clash.first), quoted(&clash.second), clash.name,
                process_q = quoted(process)
                ),
            },
        )
    })?;
    Ok(needs)
}

/// Checks that the process `process`, which needs a postgres service at
/// `need`, has a name that PostgreSQL takes as a role's name: at most
/// [`postgres::MOST_NAME_BYTES`] bytes, not starting with `pg_`, and none
/// of [`postgres::RESERVED_ROLES`].
fn check_role(
    errors: &Errors<'_>,
    process: &str,
    need: &Spanned<String>,
) -> Result<(), ManifestError> {
    let problem = if process.len() > postgres::MOST_NAME_BYTES {
        format!(
            "has a name of more than {} bytes, which PostgreSQL would cut",
            postgres::MOST_NAME_BYTES
        )
    } else if process.starts_with(postgres::RESERVED_ROLE_PREFIX) {
        format!(
            "has a name that starts with {}, which PostgreSQL keeps for its own roles",
            quoted(postgres::RESERVED_ROLE_PREFIX)
        )
    } else if postgres::RESERVED_ROLES.contains(&process) {
        "has a name that PostgreSQL reserves and refuses as a role's name".to_owned()
    } else {
        return Ok(());
    };
    Err(errors.invalid(
        &need.span(),
        format!(
            "the process {} needs a postgres service and logs in to it as a role of its own name, and it {problem}; rename the process",
            quoted(process)
        ),
    ))
}

impl Manifest {
    /// Returns the variables of each service, by service name, that a
    /// process that needs only that service receives, with the backends'
    /// host ports of `ports`, and for an smtp service its `{url}` and
    /// `{inbox_url}` as well. A backend whose port `ports` lacks renders
    /// as `<port>`.
    #[must_use]
    pub fn service_listing(
        &self,
        ports: &BTreeMap<String, u16>,
    ) -> BTreeMap<String, BTreeMap<String, String>> {
        let login = crate::service::Login::listed().with_prefix(self.mysql_prefix.as_deref());
        self.services
            .iter()
            .map(|(name, service)| {
                let mut listed =
                    crate::service::variables([(name, service)], &self.services, ports, &login);
                let urls =
                    crate::service::native::urls(name, service, &self.services, ports, &login);
                listed.extend(crate::service::native::listed_urls(&urls, service.kind));
                (name.clone(), listed)
            })
            .collect()
    }

    /// Returns the variables that `process` receives from the services it
    /// needs when it logs in with `login`, with the backends' host ports of
    /// `ports`: the
    /// [`COMMON_VARIABLES`](crate::COMMON_VARIABLES), the endpoint variable
    /// of each kind it needs, and each needed service's own `env`. A
    /// backend whose port `ports` lacks renders as `<port>`. A process that
    /// needs no service receives none.
    #[must_use]
    pub(crate) fn service_variables(
        &self,
        process: &Process,
        ports: &BTreeMap<String, u16>,
        login: &crate::service::Login,
    ) -> BTreeMap<String, String> {
        if process.needs.is_empty() {
            return BTreeMap::new();
        }
        crate::service::variables(self.needed(process), &self.services, ports, login)
    }
}
