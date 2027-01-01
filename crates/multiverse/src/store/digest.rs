//! The store's SHA-256 digest of a file, and the lowercase hex that digests
//! are written in.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use super::open;
use crate::error::Error;

/// Returns the SHA-256 digest of the file at `path` in lowercase hex.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when the file cannot be read.
pub(crate) fn file_digest(path: &Path) -> Result<String, Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: path.to_path_buf(),
        source,
    };
    let mut file = open(path).map_err(unreadable)?;
    read_digest(&mut file).map_err(unreadable)
}

/// Returns the SHA-256 digest of what is left to read of `file`, in
/// lowercase hex.
fn read_digest(file: &mut File) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex_digest(&hasher.finalize()));
        }
        hasher.update(buffer.get(..count).unwrap_or_default());
    }
}

/// Returns `bytes` in lowercase hex.
pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
