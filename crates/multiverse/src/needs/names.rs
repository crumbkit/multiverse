//! The checks of the names and paths that the `[needs.*]` and
//! `[provides.*]` tables hold.

use std::path::{Component, Path};

/// The most bytes of a need's, provide's or contract's name.
pub(super) const MOST_NAME_BYTES: usize = 64;

/// The most bytes of a provide's path. A Unix socket's whole path holds at
/// most 104 bytes on macOS, so a longer relative path is no socket mxv can
/// bind.
pub(super) const MOST_PATH_BYTES: usize = 104;

/// Reports whether `text` is the name of a need, a provide or the provide
/// that a need uses: 1 to [`MOST_NAME_BYTES`] lowercase letters, digits,
/// '-' and '_'.
pub(super) fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MOST_NAME_BYTES
        && text.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

/// Reports whether `text` names a contract: 1 to [`MOST_NAME_BYTES`]
/// letters, digits, '.', '-' and '_'.
pub(super) fn is_contract(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MOST_NAME_BYTES
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Reports whether `text` is 1 to [`MOST_PATH_BYTES`] ASCII letters,
/// digits, '.', '-', '_' and '/', so it holds no scheme, user name,
/// password, query or fragment of a URL and no secret reference.
pub(super) fn is_socket_path(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MOST_PATH_BYTES
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'/'))
}

/// Reports whether `path` is a relative path with at least one name and
/// no `..`.
pub(super) fn inside(path: &Path) -> bool {
    let mut names = 0_usize;
    for component in path.components() {
        match component {
            Component::Normal(_) => names = names.saturating_add(1),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    names > 0
}
