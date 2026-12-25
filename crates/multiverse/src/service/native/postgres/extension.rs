//! The PostgreSQL extensions that mxv creates in a postgres service's
//! database, which a manifest names in the service's `extensions`.
//!
//! The list is closed, because `mxv-provision` creates an extension as the
//! superuser, and the server that then runs the extension's code is outside
//! the sandbox. An extension that reads files, runs programs or opens
//! connections would give a sandboxed process a way out. A name joins
//! [`Extension`] only when:
//!
//! 1. an app needs it, and PostgreSQL does not trust it, because an app
//!    creates a trusted extension itself;
//! 2. it gives an ordinary role no access to files, programs or the
//!    network;
//! 3. a person has read its install script, and the script resolves no name
//!    in a way that an object in the schema `public`, which the app owns,
//!    could take over;
//! 4. two security reviews have read the pull request that adds it.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

/// A known fault of an extension's older versions, through which an app could
/// run code in the server.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fault {
    /// The fault's public name.
    pub(crate) name: &'static str,
    /// The oldest version that has neither this fault nor an older known one.
    /// `mxv up` warns of an installed version that is older.
    pub(crate) fixed_in: &'static str,
}

/// An extension that mxv creates in the database of a postgres service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Extension {
    /// pgvector, which adds the type `vector` and its indexes.
    Vector,
}

impl Extension {
    /// Every extension that mxv creates.
    pub const ALL: [Self; 1] = [Self::Vector];

    /// Returns the extension whose name is exactly `name`, or `None` when it
    /// is not on the list.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|extension| extension.as_str() == name)
    }

    /// Returns the extension's name, as `CREATE EXTENSION` takes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vector => "vector",
        }
    }

    /// Returns the name of the software that holds the extension, as a person
    /// installs and upgrades it.
    pub(crate) const fn product(self) -> &'static str {
        match self {
            Self::Vector => "pgvector",
        }
    }

    /// Returns the newest known fault through which an app could run code in
    /// the server.
    pub(crate) const fn fault(self) -> Fault {
        match self {
            Self::Vector => Fault {
                name: "CVE-2026-103484",
                fixed_in: "0.8.7",
            },
        }
    }

    /// Returns how a person installs the extension for a PostgreSQL that
    /// lacks it.
    pub(crate) const fn install(self) -> &'static str {
        match self {
            Self::Vector => {
                "for Homebrew's postgresql@18 or postgresql@19, install it with `brew install pgvector`; for any other PostgreSQL, such as one from mise, build pgvector from its source with PG_CONFIG set to the pg_config of that PostgreSQL"
            }
        }
    }
}

impl JsonSchema for Extension {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Extension".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string", "enum": Self::ALL.map(Self::as_str) })
    }
}
