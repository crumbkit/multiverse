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
    /// The words of mxv that say why the fetch failed.
    cause: &'static str,
}

/// Returns an origin for each scheme that takes a password, once with the
/// password as a person types it and once percent-encoded, and two http
/// origins whose password holds a quote character after an `@`. Nothing
/// answers at port 9 of this machine, and no network resolves `.invalid`.
/// A `git://` origin with a password is in [`unreadable_origins`], because
/// mxv refuses it before any fetch.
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
        ("ssh", "example.invalid", "accepted none of the keys"),
        ("git+ssh", "example.invalid", "accepted none of the keys"),
        ("ssh+git", "example.invalid", "accepted none of the keys"),
        ("http", "127.0.0.1:9", "git could not"),
        ("https", "127.0.0.1:9", "git could not"),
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
            cause: "git could not",
        });
    }
    origins
}

/// Returns origins that mxv reads no host from, each with a part of the
/// password. Only a person who edits a checkout's config makes one.
pub(crate) fn unreadable_origins() -> Vec<SecretOrigin> {
    [
        "git://someone:pl4nt%20t41l@example.invalid/acme/app",
        "git://someone:pl4nt t41l@example.invalid/acme/app",
        "http://someone:pl4nt/t41l@127.0.0.1:9/acme/app",
        "http://127.0.0.1:9/acme/app?private_token=pl4nt",
        "ssh://someone:pl4nt%2Ft41l@example.invalid/acme/app",
    ]
    .map(|url| SecretOrigin {
        url: url.to_owned(),
        host: "the origin",
        cause: "",
    })
    .into()
}

/// Returns the origin `url`, whose login git's `insteadOf` setting gives.
pub(crate) fn aliased(url: &str) -> SecretOrigin {
    SecretOrigin {
        url: url.to_owned(),
        host: "example.invalid",
        cause: "accepted none of the keys",
    }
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
    /// names the host and why the fetch failed. For an origin with a cause,
    /// that is a cause that mxv knows, so a cause that mxv no longer
    /// recognises fails the test.
    pub(crate) fn assert_explained(&self, printed: &str) {
        self.assert_hidden(printed);
        assert!(
            self.cause.is_empty() || !printed.contains("for a reason that mxv does not recognise"),
            "{}: an unknown cause in {printed}",
            self.url
        );
        for word in [self.host, self.cause] {
            assert!(
                printed.contains(word),
                "{}: no {word} in {printed}",
                self.url
            );
        }
    }
}

/// Returns origins written without their scheme, or with its `:` left out,
/// whose sign-in details hold the password, with a user name and without
/// one. mxv refuses each before any fetch.
pub(crate) fn origins_without_a_scheme() -> Vec<SecretOrigin> {
    ["//someone:", "https//someone:", "//:", "https//:"]
        .map(|start| SecretOrigin {
            url: format!("{start}{PASSWORD}@example.invalid/acme/app"),
            host: "the origin",
            cause: "",
        })
        .into()
}

impl SecretOrigin {
    /// Asserts that no file or directory name below `dir` holds a part of
    /// the password.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test lists every name that a run left below its own temporary directory, which no store module holds"
    )]
    pub(crate) fn assert_no_name_below(&self, dir: &std::path::Path) {
        let mut pending = vec![dir.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                for part in PARTS {
                    assert!(
                        !name.contains(part),
                        "{}: {part} names {}",
                        self.url,
                        entry.path().display()
                    );
                }
                if entry.file_type().unwrap().is_dir() {
                    pending.push(entry.path());
                }
            }
        }
    }
}
