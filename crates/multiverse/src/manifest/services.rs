//! The `[service.<name>]` tables of a manifest and the variables that they
//! give a process, as [`crate::service`] describes them.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

use super::process::check_variable;
use super::{Errors, Manifest, ManifestError, ManifestProblem, Process};
use crate::name::{is_unit_name, quoted};
use crate::phase_plan::PHASE_SETS;
use crate::service::native::postgres::PG_PREFIX;
use crate::service::{
    AWS_PREFIX, Collation, Extension, Service, ServiceKind, ServiceValue, check_resources,
    is_bucket_name, is_key_name,
};

mod needs;
mod postgres;
mod resources;
#[cfg(test)]
mod tests;

pub(super) use needs::check_needs;
use postgres::{check_collation, check_createdb, check_extensions, check_name};
use resources::{RawQueue, RawRole, RawTable, check_queue, check_role, check_table, names};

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
    /// The IAM roles that the app assumes, by name: 1 to 64 letters, digits,
    /// '-' and '_'. An empty table declares a role. No local server checks
    /// what a role may do. Only for sts.
    #[schemars(with = "Option<BTreeMap<String, RawRole>>")]
    roles: Option<Spanned<BTreeMap<Spanned<String>, RawRole>>>,
    /// Whether the service's role may create databases. The default is
    /// false. Only for postgres.
    #[schemars(with = "Option<bool>")]
    createdb: Option<Spanned<bool>>,
    /// The PostgreSQL extensions that mxv creates in the service's database
    /// before any process starts. mxv creates only the ones listed here; an
    /// app creates an extension that PostgreSQL trusts itself. Only for
    /// postgres.
    #[schemars(with = "Option<Vec<Extension>>")]
    extensions: Option<Spanned<Vec<Spanned<String>>>>,
    /// The order in which the service's database sorts text, as a server with
    /// the locale of this name sorts it. The default is the order of the
    /// bytes. It applies when mxv creates the database, and a database that
    /// exists keeps its order. Only for postgres.
    #[schemars(with = "Option<String>", extend("enum" = Collation::ALL.map(Collation::as_str)))]
    collation: Option<Spanned<String>>,
    /// Variables that each process or task that needs the service receives.
    /// A value may hold `{port}` and `{host_port}`; for dynamodb, s3, sqs,
    /// kms, ses and sts `{endpoint}`; for the other kinds `{url}`; for postgres
    /// and mysql `{database}`; for smtp `{inbox_url}`; and for a declared
    /// resource `{table.<name>}`, `{bucket.<name>}`, `{queue.<name>}`,
    /// `{queue_url.<name>}`, `{key.<name>}` or `{role_arn.<name>}`. A literal
    /// brace is written twice. No variable starts with AWS_ or PG, or is PATH
    /// or HOME.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    env: BTreeMap<Spanned<String>, Spanned<String>>,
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
    if kind == ServiceKind::Postgres {
        check_name(errors, name)?;
    }
    let present = [
        ("tables", raw.tables.as_ref().map(Spanned::span)),
        ("buckets", raw.buckets.as_ref().map(Spanned::span)),
        ("queues", raw.queues.as_ref().map(Spanned::span)),
        ("keys", raw.keys.as_ref().map(Spanned::span)),
        ("roles", raw.roles.as_ref().map(Spanned::span)),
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
    let mut checked = Service::new(kind);
    checked.createdb = check_createdb(errors, service, kind, raw.createdb.as_ref())?;
    checked.extensions = check_extensions(errors, service, kind, raw.extensions.as_ref())?;
    checked.collation = check_collation(errors, service, kind, raw.collation.as_ref())?;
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
    if let Some(roles) = &raw.roles {
        for role in roles.get_ref().keys() {
            checked.roles.insert(check_role(errors, service, role)?);
        }
    }
    checked.env = check_service_env(errors, service, &checked, &raw.env)?;
    Ok(checked)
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
            || name.starts_with(PG_PREFIX)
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
