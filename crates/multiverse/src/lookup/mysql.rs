//! The databases of a manifest's mysql services, which MySQL must be able
//! to hold, and the prefix that a checkout's own file gives them in a
//! workspace with one checkout.
//!
//! A mysql service of a checkout's own `mxv.toml` has the database
//! `<prefix>-<service>` from the workspace's first `up`, so `mxv add`
//! never renames one: MySQL has no statement that renames a database. A
//! service of the workspace manifest keeps its name. Each database holds
//! at most 64 bytes, is none of MySQL's own schemas, and differs from every
//! other in more than case. No two account names shorten to one account,
//! because two logins would then share one account and one password.

use std::path::Path;

use crate::manifest::{Manifest, ManifestError, ManifestProblem};
use crate::service::ServiceKind;
use crate::service::native::mysql::{self, account_clash, case_clash, check_database};

#[cfg(test)]
mod tests;

/// Returns `manifest`, a checkout's own file that a workspace with one
/// checkout reads from `path`, with the prefix of the checkout's folder
/// `checkout`, once its mysql databases and accounts pass the checks.
///
/// # Errors
///
/// Returns [`ManifestProblem::MysqlDatabase`] for the first database that
/// MySQL cannot hold, or else for the first two account names that get one
/// account.
pub(super) fn own(
    mut manifest: Manifest,
    checkout: &str,
    path: &Path,
) -> Result<Manifest, ManifestError> {
    let prefix = super::checkout_prefix(checkout);
    let databases = mysql_services(&manifest)
        .map(|service| (service.to_owned(), mysql::database(Some(&prefix), service)))
        .collect::<Vec<_>>();
    // The accounts that the check compares take the prefix.
    manifest.mysql_prefix = Some(prefix);
    check(path, Some(checkout), &databases, &mysql::needs(&manifest))?;
    Ok(manifest)
}

/// Returns `manifest`, a checkout's own file whose services are renamed
/// with the prefix `prefix` for a merged manifest, once its mysql databases
/// and accounts, with their merged names, pass the checks.
///
/// # Errors
///
/// As [`own`].
pub(super) fn renamed(
    manifest: Manifest,
    checkout: &str,
    prefix: &str,
    path: &Path,
) -> Result<Manifest, ManifestError> {
    let databases = mysql_services(&manifest)
        .map(|name| {
            let bare = name
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix('-'))
                .unwrap_or(name);
            (bare.to_owned(), name.to_owned())
        })
        .collect::<Vec<_>>();
    let needs = mysql::needs_of_units(&manifest, &|unit| super::prefixed(prefix, unit));
    check(path, Some(checkout), &databases, &needs)?;
    Ok(manifest)
}

/// Returns `manifest`, the workspace manifest or a merged manifest read
/// from `path`, once its mysql databases, which have the services' names,
/// and its accounts pass the checks.
///
/// # Errors
///
/// As [`own`].
pub(super) fn named(manifest: Manifest, path: &Path) -> Result<Manifest, ManifestError> {
    let databases = mysql_services(&manifest)
        .map(|name| (name.to_owned(), name.to_owned()))
        .collect::<Vec<_>>();
    check(path, None, &databases, &mysql::needs(&manifest))?;
    Ok(manifest)
}

/// Returns the names of the mysql services of `manifest`.
fn mysql_services(manifest: &Manifest) -> impl Iterator<Item = &str> {
    manifest
        .services
        .iter()
        .filter(|(_, service)| service.kind == ServiceKind::Mysql)
        .map(|(name, _)| name.as_str())
}

/// Checks each database of `databases`, each a service's name with its
/// database, then that no two differ only in case, and then that no two
/// account names of `needs` get one account.
fn check(
    path: &Path,
    checkout: Option<&str>,
    databases: &[(String, String)],
    needs: &[mysql::Need],
) -> Result<(), ManifestError> {
    let error = |service: &str, problem| ManifestError {
        path: path.to_path_buf(),
        line: None,
        problem: ManifestProblem::MysqlDatabase {
            checkout: checkout.map(str::to_owned),
            service: service.to_owned(),
            problem: Box::new(problem),
        },
    };
    for (service, database) in databases {
        check_database(database).map_err(|problem| error(service, problem))?;
    }
    if let Some(problem) = case_clash(databases.iter().map(|(_, database)| database.as_str())) {
        let mysql::DatabaseProblem::CaseClash { name, .. } = &problem else {
            return Ok(());
        };
        let service = databases
            .iter()
            .find(|(_, database)| database == name)
            .map_or_else(|| name.clone(), |(service, _)| service.clone());
        return Err(error(&service, problem));
    }
    if let Some((need, problem)) = account_clash(needs) {
        let service = databases
            .iter()
            .find(|(_, database)| *database == need.database)
            .map_or(need.service.as_str(), |(service, _)| service.as_str());
        return Err(error(service, problem));
    }
    Ok(())
}
