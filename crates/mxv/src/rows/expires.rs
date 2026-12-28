//! When an archive expires, as `mxv list --archived` shows it.

use std::fmt;

use crumbkit::Shown;
use crumbkit::schemars::{JsonSchema, Schema, SchemaGenerator};
use crumbkit::serde::{Serialize, Serializer};
use multiverse::phase::calendar::civil_from_days;

/// When an archive expires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(crate = "crumbkit::serde")]
#[schemars(crate = "crumbkit::schemars")]
struct Parts {
    /// The date in UTC, such as 2027-01-25, from which `mxv clean --expire`
    /// deletes the archive, or null when it never does.
    date: Option<String>,
    /// Why `mxv clean --expire` never deletes the archive, or null.
    never: Option<String>,
}

/// When an archive expires: a date, or never with the reason. It prints as
/// `2027-01-25` or as `never: it holds local commits`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Expires(Parts);

impl Expires {
    /// Returns the expiry at `time`, in seconds since the Unix epoch.
    pub(crate) fn at(time: u64) -> Self {
        // A u64 of seconds divided into days always fits in an i64.
        let days = i64::try_from(time / 86_400).unwrap_or(i64::MAX);
        let (year, month, day) = civil_from_days(days);
        Self(Parts {
            date: Some(format!("{year:04}-{month:02}-{day:02}")),
            never: None,
        })
    }

    /// Returns no expiry, for `reason`.
    pub(crate) const fn never(reason: String) -> Self {
        Self(Parts {
            date: None,
            never: Some(reason),
        })
    }
}

impl fmt::Display for Expires {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.never {
            Some(reason) => write!(formatter, "never: {reason}"),
            None => formatter.write_str(self.0.date.as_deref().unwrap_or_default()),
        }
    }
}

impl Shown for Expires {
    fn json<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }

    fn schema(generator: &mut SchemaGenerator) -> Schema {
        Parts::json_schema(generator)
    }
}

crumbkit::shown!(Expires);
