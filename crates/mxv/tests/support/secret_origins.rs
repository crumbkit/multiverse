//! Origins that hold a made-up password, for the tests of what mxv prints
//! when git cannot fetch from one.

use std::fmt::Write as _;

/// The made-up password. Each of its four parts stands in no other text of
/// a test, so an output that holds one of them shows a part of the password.
const PASSWORD: &str = "pl4nt@m1d:n3xt%zz t41l";

/// The parts of [`PASSWORD`].
const PARTS: [&str; 4] = ["pl4nt", "m1d", "n3xt", "t41l"];

/// An origin that no fetch reaches, with what an error about it still says.
pub(crate) struct SecretOrigin {
    /// The origin's URL, which holds [`PASSWORD`].
    pub(crate) url: String,
    /// The host that the error names.
    host: &'static str,
    /// The words of git or ssh that say why the fetch failed.
    cause: &'static str,
}

/// Returns an origin for each scheme that takes a password, once with the
/// password as a person types it and once percent-encoded, and two http
/// origins whose password holds a quote character after an `@`. Nothing
/// answers at port 9 of this machine, and no network resolves `.invalid`.
/// The caller answers the SSH origins with the `told` mode of the fake ssh.
pub(crate) fn secret_origins() -> Vec<SecretOrigin> {
    let mut encoded = String::new();
    for character in PASSWORD.chars() {
        if character.is_ascii_alphanumeric() {
            encoded.push(character);
        } else {
            write!(encoded, "%{:02X}", u32::from(character)).unwrap();
        }
    }
    let mut origins = Vec::new();
    for (scheme, host, cause) in [
        ("ssh", "example.invalid", "Permission denied (publickey)."),
        (
            "git+ssh",
            "example.invalid",
            "Permission denied (publickey).",
        ),
        (
            "ssh+git",
            "example.invalid",
            "Permission denied (publickey).",
        ),
        ("git", "example.invalid", "unable to look up"),
        ("http", "127.0.0.1:9", "unable to access"),
        ("https", "127.0.0.1:9", "unable to access"),
    ] {
        for password in [PASSWORD, &encoded] {
            origins.push(SecretOrigin {
                url: format!("{scheme}://someone:{password}@{host}/acme/app"),
                host,
                cause,
            });
        }
    }
    for quote in ['\'', '"'] {
        origins.push(SecretOrigin {
            url: format!("http://someone:pl4nt@m1d{quote}t41l@127.0.0.1:9/acme/app"),
            host: "127.0.0.1:9",
            cause: "unable to access",
        });
    }
    origins
}

impl SecretOrigin {
    /// Asserts that `printed`, all that a command printed, holds no part of
    /// the password.
    pub(crate) fn assert_hidden(&self, printed: &str) {
        for part in PARTS {
            assert!(
                !printed.contains(part),
                "{}: {part} is in {printed}",
                self.url
            );
        }
    }

    /// Asserts that `printed` holds no part of the password, and that it
    /// names the host and why the fetch failed.
    pub(crate) fn assert_explained(&self, printed: &str) {
        self.assert_hidden(printed);
        for word in [self.host, self.cause] {
            assert!(
                printed.contains(word),
                "{}: no {word} in {printed}",
                self.url
            );
        }
    }
}
