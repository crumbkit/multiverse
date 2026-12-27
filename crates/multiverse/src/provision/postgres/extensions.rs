//! The extensions that the provisioning creates in a service's database.
//!
//! The provisioning creates them last, after every database and role
//! stands, in a session of its own in each database, which `enter` opens.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::service::Extension;
use crate::service::native::postgres::identifier;

/// Appends, for each database of `extensions`, a session that creates the
/// extensions that it lacks in the schema `public`, where an app's search
/// path finds them. A database that has an extension keeps it as it is, also
/// in another schema or of another version. Each statement commits on its
/// own, so a run that dies leaves an extension whole or absent, and the next
/// run goes on. An extension that a service no longer names stays.
pub(super) fn create(extensions: &BTreeMap<String, BTreeSet<Extension>>, sql: &mut String) {
    for (database, names) in extensions {
        if names.is_empty() {
            continue;
        }
        super::enter(database, sql);
        for name in names {
            let _ = writeln!(
                sql,
                "CREATE EXTENSION IF NOT EXISTS {} SCHEMA \"public\";",
                identifier(name.as_str())
            );
        }
    }
}
