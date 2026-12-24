//! The form in which mxv shows text that it did not choose, whose rules phase
//! holds.

pub use phase::{each_in_quotes, in_quotes, printable};

/// Returns `value` between backticks when it holds nothing that [`in_quotes`]
/// escapes, and as [`in_quotes`] shows it otherwise, for the `AGENTS.md` of a
/// workspace, whose text stays the same for a plain name.
pub(crate) fn in_code(value: &(impl std::fmt::Display + ?Sized)) -> String {
    let (plain, quoted) = (value.to_string(), in_quotes(value));
    if quoted.len() == plain.len() + 2 {
        format!("`{plain}`")
    } else {
        quoted
    }
}

/// Returns `path` as [`in_quotes`] shows it.
pub(crate) fn path_in_quotes(path: &std::path::Path) -> String {
    in_quotes(&path.display())
}

/// Reads `bytes` as JSON. An error can repeat words of the file that `bytes`
/// come from, so its text stands as [`in_quotes`] writes it.
pub(crate) fn read_json<'a, T: serde::Deserialize<'a>>(
    bytes: &'a [u8],
) -> Result<T, serde_json::Error> {
    serde_json::from_slice(bytes).map_err(|error| serde::de::Error::custom(in_quotes(&error)))
}

/// Returns `path` inside the first of the checkouts `folders`, or inside `api`
/// when there is none, as the example of a message shows it.
pub(crate) fn inside_first(folders: &[String], path: &str) -> String {
    let folder = folders.first().map_or("api", String::as_str);
    in_quotes(&format!("{folder}/{path}"))
}
