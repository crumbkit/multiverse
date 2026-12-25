//! Checks what only a postgres service declares: the name that its database
//! and owner role take, and whether that role may create databases.

use toml::Spanned;

use crate::manifest::{Errors, ManifestError};
use crate::name::quoted;
use crate::service::ServiceKind;
use crate::service::native::postgres;

/// Checks that the postgres service `name` can name its database and,
/// after its prefix, its owner role.
pub(super) fn check_name(errors: &Errors<'_>, name: &Spanned<String>) -> Result<(), ManifestError> {
    let service = name.get_ref();
    if service.len() > postgres::most_service_bytes() {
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
    if postgres::CLUSTER_DATABASES.contains(&service.as_str()) {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the postgres service {service_q} has the name of a database that every PostgreSQL cluster holds for itself; rename the service",
                service_q = quoted(service)
            ),
        ));
    }
    Ok(())
}

/// Checks the `createdb` of the service `service` of `kind`, which only a
/// postgres service declares, and returns it, `false` when it is missing.
pub(super) fn check_createdb(
    errors: &Errors<'_>,
    service: &str,
    kind: ServiceKind,
    raw: Option<&Spanned<bool>>,
) -> Result<bool, ManifestError> {
    if let Some(createdb) = raw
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
    Ok(raw.is_some_and(|createdb| *createdb.get_ref()))
}
