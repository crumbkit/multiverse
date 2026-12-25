//! The servers that mxv admits by the SHA-256 digest of their program's
//! file, and never runs to read a version: Floci, whose native binary
//! starts its server when it runs.
//!
//! mxv carries the digest of each build of the version it runs, as the
//! release's `sha256sums.txt` lists them, and admits a program whose file
//! has one of those digests as that version. A program with any other
//! digest is refused. mxv downloads nothing.

use std::path::Path;

use super::facts::Facts;
use super::{BinaryRefusal, BinaryRefusalCode, BinaryVersion};
use crate::printable::in_quotes;
use crate::store::file_digest;

#[cfg(test)]
mod tests;

/// One build of a pinned server: its platform and its SHA-256 digest.
pub(super) struct Pin {
    /// The platform, as the release's asset names it, such as
    /// `darwin-arm64`.
    pub(super) platform: &'static str,
    /// The SHA-256 digest of the build's file, in lowercase hex.
    pub(super) sha256: &'static str,
}

/// The four builds of Floci 2.7.0 that mxv runs, from the release's
/// `sha256sums.txt` at tag 2.7.0, commit a1562d0e.
pub(super) const FLOCI_PINS: &[Pin] = &[
    Pin {
        platform: "darwin-amd64",
        sha256: "f12bf83f678b5d7fedfdc29697aff828e85a7c9b968c4ccfed7bca44300fe778",
    },
    Pin {
        platform: "darwin-arm64",
        sha256: "92942cac5540860f73e75cf34fb519bb0a86303425ddd991544e9d24c2d3e418",
    },
    Pin {
        platform: "linux-amd64",
        sha256: "ce417f693d03c28efb4f12048c3e60d48c14816d413e36a245c6e44624d8ecc1",
    },
    Pin {
        platform: "linux-arm64",
        sha256: "379c7f9f40c31bb267af87478d85caff659ae1fa77fd1523e83763bbbe5a97fa",
    },
];

/// Returns the version of `facts` when the file at `path` has the digest
/// of one of `pins`. It reads the whole file, about 325 MB for Floci, and
/// never runs it.
///
/// # Errors
///
/// Returns [`BinaryRefusalCode::TooOld`] when its digest is none of
/// `pins`, and [`BinaryRefusalCode::Missing`] when the file cannot be read.
pub(super) fn check(
    path: &Path,
    pins: &[Pin],
    facts: &Facts,
) -> Result<BinaryVersion, BinaryRefusal> {
    let program = facts.programs.first().map_or("", |program| program.name);
    let shown = in_quotes(&path.display());
    let (title, floor, install) = (facts.title, facts.floor, facts.install);
    let digest = file_digest(path).map_err(|_| BinaryRefusal {
        code: BinaryRefusalCode::Missing,
        program,
        message: format!("mxv could not read {shown} to check its digest; {install}"),
    })?;
    let pinned = pins.iter().any(|pin| pin.sha256 == digest);
    let version = BinaryVersion::parse(floor).filter(|_| pinned);
    let platforms: Vec<&str> = pins.iter().map(|pin| pin.platform).collect();
    version.ok_or_else(|| BinaryRefusal {
        code: BinaryRefusalCode::TooOld,
        program,
        message: format!(
            "{shown} has the SHA-256 digest {digest}, which is none of the builds of {title} {floor} that mxv runs, for {}; {install}",
            platforms.join(", ")
        ),
    })
}
