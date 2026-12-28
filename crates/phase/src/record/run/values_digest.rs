//! The keyed digest of the values that a host process started with, as the
//! run record holds it.

use serde::{Deserialize, Serialize};

use crate::env::EnvDigest;
use crate::record::{BadHex, hex_id};

/// The keyed digest of the values of the variables that a process's plan
/// names in [`ProcessPlan::compared`](crate::ProcessPlan::compared): 64
/// lowercase hexadecimal digits of the 32 bytes of an [`EnvDigest`]. It is a
/// type of its own, so nothing compares it with a
/// [`PlanHash`](super::PlanHash).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ValuesDigest(String);

impl From<&EnvDigest> for ValuesDigest {
    fn from(digest: &EnvDigest) -> Self {
        Self(
            digest
                .bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }
}

impl TryFrom<String> for ValuesDigest {
    type Error = BadHex;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        hex_id(text).map(Self)
    }
}

impl From<ValuesDigest> for String {
    fn from(digest: ValuesDigest) -> Self {
        digest.0
    }
}
