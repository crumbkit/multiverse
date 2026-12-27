//! The versions of the run record, and what each one added.

use serde::{Deserialize, Serialize};

/// The version of the run record. phase reads every version and writes
/// only the newest, [`RUN_VERSION`]. Each version adds fields that an
/// older record lacks and that read as their defaults, so a later version
/// adds a variant here and needs no other read path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum RunSchema {
    /// `phase/run/v1`, whose host entries hold neither how the process
    /// ended nor its restart policy. It reads as v3 with neither.
    #[serde(rename = "phase/run/v1")]
    V1,
    /// `phase/run/v2`, which adds `ended` and `restart` to host entries. It
    /// reads as v3 with no readiness recorded.
    #[serde(rename = "phase/run/v2")]
    V2,
    /// `phase/run/v3`, which adds `ready` to host process and container
    /// entries. A phase that reads only v2 refuses it as written by a newer
    /// phase. It reads as v4 with no sandbox recorded.
    #[serde(rename = "phase/run/v3")]
    V3,
    /// `phase/run/v4`, which adds `sandbox` to host process entries. A
    /// phase that reads only v3 refuses it as written by a newer phase. It
    /// reads as v5 with no oneshot completed.
    #[serde(rename = "phase/run/v4")]
    V4,
    /// `phase/run/v5`, which adds `oneshot` and `completed` to host process
    /// entries. A phase that reads only v4 refuses it as written by a newer
    /// phase. It reads as v6 with no part of the plan recorded.
    #[serde(rename = "phase/run/v5")]
    V5,
    /// `phase/run/v6`, which adds `part_hash` to host process entries. A
    /// phase that reads only v5 refuses it as written by a newer phase. It
    /// reads as v7 with no start of the log recorded.
    #[serde(rename = "phase/run/v6")]
    V6,
    /// `phase/run/v7`, which adds `log_start` to host process entries. A
    /// phase that reads only v6 refuses it as written by a newer phase. It
    /// reads as v8 with no values recorded.
    #[serde(rename = "phase/run/v7")]
    V7,
    /// `phase/run/v8`, which adds `values` to host process entries. A phase
    /// that reads only v7 refuses it as written by a newer phase.
    #[serde(rename = "phase/run/v8")]
    V8,
}

impl RunSchema {
    /// The version that phase writes.
    pub(crate) const CURRENT: Self = Self::V8;
}

/// The newest version of the run record that this phase reads, and the one
/// it writes.
///
/// A keeper that an older phase started reads the record before each
/// write. Once a newer phase rewrites the record in this version, that
/// keeper refuses it as written by a newer phase, notes each refused write
/// in its diagnostic log, and records nothing more, until phase starts its
/// process again with a keeper of its own.
pub(crate) const RUN_VERSION: u32 = 8;
