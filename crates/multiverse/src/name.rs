//! The name of a workspace, which is also the name of its directory and of
//! each new branch that its checkouts are on. A checkout that starts on a
//! branch of its origin has that branch's [`BranchName`](crate::BranchName).
//!
//! A name holds 1 to [`MOST_NAME_BYTES`] lowercase ASCII letters, digits,
//! `-`, `_` and `.`. It starts with a letter or a digit, holds no `..`, and
//! does not end with `.` or `.lock`. These rules keep the name usable both
//! as a directory name and as a git branch name, so the same text names the
//! workspace, its directory and its branches. Names are lowercase, so two
//! names never refer to the same record on a file system that ignores case,
//! such as the default one on macOS, and a name is never `HEAD`. The type
//! and its rule are phase's, which names the run directories and docker
//! objects of a workspace by it.

pub use phase::{BadName, MOST_NAME_BYTES, WorkspaceName};

#[cfg(test)]
mod tests;

/// Reports whether `name` is a valid name of a manifest's process,
/// container, volume or port: 1 to [`MOST_NAME_BYTES`] ASCII letters,
/// digits, `-` and `_`, starting with a letter or a digit. Such a name
/// never holds a `.`. The rule is phase's, whose processes, ports and
/// volumes take the same names.
pub(crate) fn is_unit_name(name: &str) -> bool {
    phase::is_unit_name(name)
}

/// The most bytes of a name or a value that a message quotes.
const MOST_QUOTED_BYTES: usize = 32;

/// Reports whether a message may quote `text`, a name or a value of a
/// file: 1 to 32 bytes that are all lowercase ASCII letters, digits, '-',
/// '_' and '.', such as `api-server` or `postgres.16`, or all uppercase
/// ASCII letters, digits and '_', such as `RUST_LOG`.
///
/// Any other text is left out of a message, because a secret can be
/// written where a name or a value belongs. The check refuses every text
/// with a ':', '/', '@', '?', '#' or a space, so no secret reference and
/// no URL with a password is quoted, and it refuses text that mixes upper
/// and lower case or is longer than 32 bytes, which most tokens do, such
/// as `ghp_` tokens. A character check cannot tell every token from a
/// name: a token of at most 32 bytes in one case, such as a 32-digit
/// lowercase hex key or an uppercase access key id, is still quoted.
#[must_use]
pub fn is_quotable(text: &str) -> bool {
    let lower = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
    };
    let upper = |byte: u8| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_';
    !text.is_empty()
        && text.len() <= MOST_QUOTED_BYTES
        && (text.bytes().all(lower) || text.bytes().all(upper))
}

/// A name or a value of a file as a message quotes it, which [`quoted`]
/// returns.
#[derive(Clone, Copy, Debug)]
#[must_use]
pub struct Quoted<'a>(&'a str);

/// Returns `text` as a message quotes it: in backticks when
/// [`is_quotable`] holds, and otherwise as the words `(not quoted)`, so
/// the message's file and line say where the text is without printing it.
pub const fn quoted(text: &str) -> Quoted<'_> {
    Quoted(text)
}

impl std::fmt::Display for Quoted<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if is_quotable(self.0) {
            write!(formatter, "`{}`", self.0)
        } else {
            formatter.write_str("(not quoted)")
        }
    }
}

/// The most bytes of a path that a message quotes, the bound of a socket
/// path.
const MOST_QUOTED_PATH_BYTES: usize = 104;

/// A path of a file as a message quotes it, which [`quoted_path`]
/// returns.
#[derive(Clone, Copy, Debug)]
#[must_use]
pub struct QuotedPath<'a>(&'a std::path::Path);

/// Returns `path` as a message quotes it: in backticks when it holds at
/// most 104 bytes and each of its names is [`is_quotable`], such as
/// `cli/starmap.toml` or `/data`, and otherwise as the words
/// `(not quoted)`. A path with a ':', an '@', a space, a name of more than
/// 32 bytes or more than 104 bytes in all is never printed, so a URL or a
/// secret reference written where a path belongs stays out of a message,
/// and so does a long token split into names by '/'.
pub const fn quoted_path(path: &std::path::Path) -> QuotedPath<'_> {
    QuotedPath(path)
}

impl QuotedPath<'_> {
    /// Reports whether the path is printed.
    #[must_use]
    pub fn is_quotable(&self) -> bool {
        use std::path::Component;
        self.0.as_os_str().len() <= MOST_QUOTED_PATH_BYTES
            && self.0.components().next().is_some()
            && self.0.components().all(|component| match component {
                Component::Normal(name) => name.to_str().is_some_and(is_quotable),
                Component::RootDir | Component::CurDir | Component::ParentDir => true,
                Component::Prefix(_) => false,
            })
    }
}

impl std::fmt::Display for QuotedPath<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_quotable() {
            write!(formatter, "`{}`", self.0.display())
        } else {
            formatter.write_str("(not quoted)")
        }
    }
}
