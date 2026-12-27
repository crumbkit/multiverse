//! The order of text in a service's database, which its `collation` names.
//!
//! The provisioning creates such a database with the ICU locale of
//! [`Collation::icu_locale`], from `template0`, because PostgreSQL refuses
//! another locale than the template's from any other template. Before the
//! run changes anything, it tries that locale, so a PostgreSQL without ICU
//! fails the run and leaves the cluster as it was. PostgreSQL cannot change
//! the locale of a database that exists, so the provisioning leaves one as
//! it is, and `mxv up` warns while a database has another order than its
//! service names. A service that names no collation any more keeps its
//! database's order.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use super::rename::{QUERY_WAIT, listed_databases};
use crate::disk::service_data::ServiceSecret;
use crate::manifest::Manifest;
use crate::printable::path_in_quotes;
use crate::service::native::postgres::{identifier, literal};
use crate::service::{Collation, ServiceKind};

/// Returns the collation of each database of `manifest` whose postgres
/// service names one.
pub(crate) fn collations(manifest: &Manifest) -> BTreeMap<String, Collation> {
    manifest
        .services
        .iter()
        .filter(|(_, service)| service.kind == ServiceKind::Postgres)
        .filter_map(|(name, service)| Some((name.clone(), service.collation?)))
        .collect()
}

/// Appends, for each different collation of `collations`, a statement that
/// makes a temporary collation of its ICU locale and drops it again. On a
/// PostgreSQL without ICU it fails and says which one to install. It runs
/// also when every database exists, because such a server refuses each
/// connection to a database with an ICU locale.
pub(super) fn try_icu(collations: &BTreeMap<String, Collation>, sql: &mut String) {
    let different: BTreeSet<Collation> = collations.values().copied().collect();
    for collation in different {
        let _ = writeln!(
            sql,
            "DO $mxv$ BEGIN CREATE COLLATION pg_temp.mxv_icu (provider = icu, locale = {}); DROP COLLATION pg_temp.mxv_icu; EXCEPTION WHEN feature_not_supported THEN RAISE EXCEPTION 'the manifest names a `collation`, and this PostgreSQL was built without ICU, which mxv needs for it; put a PostgreSQL with ICU on PATH, such as the one of Homebrew or Postgres.app, or remove `collation`, and run up again'; END $mxv$;",
            literal(collation.icu_locale())
        );
    }
}

/// Returns the end of the `CREATE DATABASE` of a database with `collation`,
/// which is empty without one.
pub(super) fn order(collation: Option<Collation>) -> String {
    collation.map_or_else(String::new, |collation| {
        format!(
            " LOCALE_PROVIDER icu ICU_LOCALE {} TEMPLATE template0",
            literal(collation.icu_locale())
        )
    })
}

/// Returns which databases of `collations` exist in the cluster on `port`
/// with another order than their collation gives, as [`listed_databases`]
/// asks it. It asks nothing when `collations` is empty.
///
/// PostgreSQL 15 and 16 name the column of the ICU locale `daticulocale`,
/// and later versions `datlocale`, so the query reads both by name from the
/// row's JSON.
pub(crate) fn in_another_order(
    psql: &Path,
    port: u16,
    secret: &ServiceSecret,
    collations: &BTreeMap<String, Collation>,
) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let different: BTreeSet<Collation> = collations.values().copied().collect();
    for collation in different {
        let names: BTreeSet<String> = collations
            .iter()
            .filter(|(_, named)| **named == collation)
            .map(|(name, _)| name.clone())
            .collect();
        let listed: Vec<String> = names.iter().map(|name| literal(name)).collect();
        let query = format!(
            "SELECT datname FROM pg_database d WHERE datname IN ({}) AND (d.datlocprovider <> 'i' OR coalesce(to_jsonb(d)->>'datlocale', to_jsonb(d)->>'daticulocale') IS DISTINCT FROM {})",
            listed.join(", "),
            literal(collation.icu_locale())
        );
        found.extend(listed_databases(
            psql, port, secret, &query, &names, QUERY_WAIT,
        ));
    }
    found
}

/// Returns the warning of `mxv up` for each database of `collations` that
/// `others` holds, because it has another order than its service names.
/// `cluster` is the directory of the workspace's cluster. The warning about
/// a database of `createdb` also gives the statement with which its app can
/// create it again, since that app can drop it.
pub(crate) fn order_warnings(
    collations: &BTreeMap<String, Collation>,
    others: &BTreeSet<String>,
    createdb: &BTreeSet<String>,
    cluster: &Path,
) -> Vec<String> {
    collations
        .iter()
        .filter(|(name, _)| others.contains(*name))
        .map(|(name, collation)| {
            let again = if createdb.contains(name) {
                format!(
                    ". A process or task of the service can also drop the database over `postgres` and create it with `CREATE DATABASE {}{};`, and the `mxv up` after that repairs it",
                    identifier(name),
                    order(Some(*collation))
                )
            } else {
                String::new()
            };
            format!(
                "the database `{name}` was made without the order that its service names, `collation = \"{}\"`, and PostgreSQL cannot change the order of an existing database, so `{name}` keeps its data and its old order. To get the new order, save what you need with `pg_dump`, run `mxv down`, move the directory {} away and run `mxv up`, which makes an empty cluster. That directory holds every postgres database of this workspace{again}",
                collation.as_str(),
                path_in_quotes(cluster)
            )
        })
        .collect()
}
