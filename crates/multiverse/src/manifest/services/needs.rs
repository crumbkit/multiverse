//! Checks the `needs` of a process or task: which services it needs, and
//! that its own variables and its name fit them.

use std::collections::BTreeMap;

use toml::Spanned;

use crate::manifest::{Errors, ManifestError, ManifestProblem};
use crate::name::quoted;
use crate::service::native::postgres;
use crate::service::{AWS_PREFIX, AWS_REGION, Service, ServiceKind, check_bindings, gives_aws};

/// Checks the `needs` of the process or task `process`: each names a
/// service of `services` or of `joined`, once, and no variable that the
/// process sets itself, or the task lists as a secret, in `own` is one that
/// [`aws_refusal`] refuses, starts with `PG` when it needs a postgres
/// service, or is one that a needed service binds. Two
/// needed services may not bind one variable to different values. A
/// process, which `logs_in` marks, logs in to a postgres service as a role
/// of its own name, which PostgreSQL must neither keep for itself nor cut.
/// It returns the service names.
pub(in crate::manifest) fn check_needs(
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
    let aws_needed = gives_aws(needed.iter().map(|(_, service)| *service));
    let (kind, sets) = if logs_in {
        ("process", "sets")
    } else {
        ("task", "lists the secret")
    };
    for variable in own {
        let name = variable.get_ref();
        if postgres_needed && name.starts_with(postgres::PG_PREFIX) {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the {kind} {process_q} {sets} {name_q}, and a {kind} that needs a postgres service receives only the PG variables that mxv sets",
                    process_q = quoted(process), name_q = quoted(name)
                ),
            ));
        }
        if let Some(reason) = aws_refusal(name, aws_needed, logs_in) {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the {kind} {process_q} {sets} {name_q}, and {reason}",
                    process_q = quoted(process),
                    name_q = quoted(name)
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
                    "the {kind} {process_q} {sets} {name_q}, which the service {service_q} that it needs also sets",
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

/// Returns why a process, or a task when `process` is false, that needs a
/// service may not set the variable `name` itself, or `None` when no rule
/// about `AWS_` variables refuses it. `aws_needed` says whether a needed
/// service gives it the AWS variables. The local backends answer for one
/// region, so mxv sets `AWS_REGION` then, and otherwise the manifest may.
/// Every other `AWS_` variable could lead to a real AWS account.
fn aws_refusal(name: &str, aws_needed: bool, process: bool) -> Option<String> {
    let (kind, may) = if process {
        ("process", "set")
    } else {
        ("task", "list")
    };
    if !name.starts_with(AWS_PREFIX) {
        return None;
    }
    match (aws_needed, name == AWS_REGION) {
        (false, true) => None,
        (true, true) => Some(format!(
            "mxv sets the region itself for the AWS services that the {kind} needs"
        )),
        (true, false) => Some(format!(
            "a {kind} that needs a service receives only the AWS_ variables that mxv sets"
        )),
        (false, false) => Some(format!(
            "`{AWS_REGION}` is the only AWS_ variable that a {kind} may {may} when it needs only databases, a cache or mail"
        )),
    }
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
