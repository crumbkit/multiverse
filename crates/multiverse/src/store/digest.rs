//! The store's SHA-256 digest of bytes, and the lowercase hex that digests
//! are written in.

use sha2::{Digest as _, Sha256};

/// Returns the SHA-256 digest of `bytes` in lowercase hex.
pub(crate) fn bytes_digest(bytes: &[u8]) -> String {
    hex_digest(&Sha256::digest(bytes))
}

/// Returns `bytes` in lowercase hex.
pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
