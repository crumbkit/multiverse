//! The keyed digest of an app's variables, which phase compares to tell
//! whether the variables changed without holding their values.

use hmac::{Hmac, KeyInit as _, Mac as _};
use secrecy::ExposeSecret;
use sha2::Sha256;

use crate::redacted::Redacted;

/// Returns a digest of `vars` under `key`: HMAC-SHA256 under `key` over
/// each name and then its value, each after its length as eight big-endian
/// bytes. A value may be a secret, such as a postgres role's password, so
/// the digest resists a search for a value by anyone without the key.
pub(super) fn keyed_digest(key: &[u8; 32], vars: &[(String, Redacted)]) -> [u8; 32] {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else {
        // HMAC takes a key of any length, so this never happens.
        return [0; 32];
    };
    for (name, value) in vars {
        for bytes in [name.as_bytes(), value.expose_secret().as_bytes()] {
            mac.update(&(bytes.len() as u64).to_be_bytes());
            mac.update(bytes);
        }
    }
    mac.finalize().into_bytes().into()
}
