//! Memory that phase overwrites with zeros once it no longer needs a value.

use std::io;

use secrecy::zeroize::Zeroize;
use secrecy::{ExposeSecret, ExposeSecretMut, SecretBox};

/// Overwrites `bytes` with zeros, which the compiler may not leave out,
/// because the zeroed bytes are then read through [`std::hint::black_box`].
pub(crate) fn zero(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(&*bytes);
}

/// The buffer that an environment writes a value into. It holds the bytes
/// in a [`SecretBox`], which overwrites them with zeros when it drops
/// (BASE-24). When a write needs more room, it copies the bytes into a
/// larger buffer and overwrites the old one with zeros, so no copy of the
/// value is left in memory that the allocator freed. The zeroing is best
/// effort: the environment itself, the operating system's pipe buffers and
/// the `docker` program may hold their own copies. Its bytes are read with
/// [`ExposeSecret::expose_secret`], in the files that rust-standards.toml's
/// BASE-24 binding lists.
#[derive(Default)]
pub(crate) struct ZeroingBuffer(SecretBox<Vec<u8>>);

impl ExposeSecret<[u8]> for ZeroingBuffer {
    /// Returns the bytes written so far.
    fn expose_secret(&self) -> &[u8] {
        self.0.expose_secret()
    }
}

impl io::Write for ZeroingBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let held = self.0.expose_secret_mut();
        let needed = held.len() + bytes.len();
        if needed > held.capacity() {
            let mut larger = Vec::with_capacity(needed.max(held.capacity() * 2).max(64));
            larger.extend_from_slice(held);
            held.zeroize();
            *held = larger;
        }
        held.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
