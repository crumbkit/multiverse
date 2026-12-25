//! Checks what only a postgres service declares: the name that its database
//! and owner role take, whether that role may create databases, and the
//! extensions that mxv creates.

use std::collections::BTreeSet;

use toml::Spanned;

use crate::manifest::{Errors, ManifestError};
use crate::name::quoted;
use crate::service::native::postgres;
use crate::service::{Extension, ServiceKind};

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

/// Checks the `extensions` of the service `service` of `kind`, which only a
/// postgres service declares, and returns them, none when the key is
/// missing. Each name is one of [`Extension::ALL`], once.
pub(super) fn check_extensions(
    errors: &Errors<'_>,
    service: &str,
    kind: ServiceKind,
    raw: Option<&Spanned<Vec<Spanned<String>>>>,
) -> Result<BTreeSet<Extension>, ManifestError> {
    let mut extensions = BTreeSet::new();
    let Some(raw) = raw else {
        return Ok(extensions);
    };
    if kind != ServiceKind::Postgres {
        return Err(errors.invalid(
            &raw.span(),
            format!(
                "the service {service_q} of kind {kind} declares `extensions`, and only a postgres service declares `extensions`",
                service_q = quoted(service)
            ),
        ));
    }
    for name in raw.get_ref() {
        let extension = Extension::parse(name.get_ref()).ok_or_else(|| {
            let listed = Extension::ALL.map(|extension| format!("`{}`", extension.as_str()));
            errors.invalid(
                &name.span(),
                format!(
                    "the postgres service {service_q} names the extension {}, and mxv creates only {}; an app creates an extension that PostgreSQL trusts, such as `pg_trgm` or `pgcrypto`, itself with `CREATE EXTENSION`, and needs no key for it",
                    quoted(name.get_ref()),
                    listed.join(", "),
                    service_q = quoted(service)
                ),
            )
        })?;
        if !extensions.insert(extension) {
            return Err(errors.invalid(
                &name.span(),
                format!(
                    "the service {service_q} declares the extension {} twice",
                    quoted(extension.as_str()),
                    service_q = quoted(service)
                ),
            ));
        }
    }
    Ok(extensions)
}
