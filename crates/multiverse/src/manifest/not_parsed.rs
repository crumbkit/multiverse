//! The sentence that names a manifest that does not parse, by the key path
//! of the value at fault and a fixed code for the kind of problem.
//!
//! The sentence holds no message of toml or serde, because serde's
//! messages quote the value they are about, such as a 1Password reference
//! written as a bare string where a table belongs, or a `check` command
//! written as one string where a list of words belongs.

use std::ops::Range;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::name::is_bare_key;

/// The step of the parse that failed.
#[derive(Clone, Copy)]
pub(super) enum Stage {
    /// The text is not valid TOML.
    Syntax,
    /// The text is valid TOML that does not match the manifest schema.
    Schema,
}

/// The kind of a schema problem, read from the fixed words that start
/// serde's message. Only these words are read, and nothing of the rest of
/// the message reaches the sentence, except the name of a missing key,
/// which comes from the schema and never from the file.
enum Kind {
    /// serde's `invalid type: ...`.
    InvalidType,
    /// serde's `invalid value: ...`.
    InvalidValue,
    /// serde's `invalid length ...`.
    InvalidLength,
    /// serde's `unknown variant ...`.
    UnknownVariant,
    /// serde's ``missing field `<name>` ``, with the name when it is a
    /// plain key name.
    MissingField(Option<String>),
    /// serde's `duplicate field ...`.
    DuplicateField,
    /// Any other message, such as one that a later toml release adds.
    Other,
}

impl Kind {
    /// Returns the kind of the schema problem whose message is `message`.
    fn of(message: &str) -> Self {
        let message = message.trim_start();
        if message.starts_with("invalid type:") {
            Self::InvalidType
        } else if message.starts_with("invalid value:") {
            Self::InvalidValue
        } else if message.starts_with("invalid length ") {
            Self::InvalidLength
        } else if message.starts_with("unknown variant ") {
            Self::UnknownVariant
        } else if let Some(rest) = message.strip_prefix("missing field ") {
            Self::MissingField(key_name(rest))
        } else if message.starts_with("duplicate field ") {
            Self::DuplicateField
        } else {
            Self::Other
        }
    }
}

/// Returns the name in ``rest``, which follows `missing field `, when it is
/// one word of letters, digits, `_` and `-` between backticks.
fn key_name(rest: &str) -> Option<String> {
    let name = rest.strip_prefix('`')?.strip_suffix('`')?;
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    plain.then(|| name.to_owned())
}

/// Returns the sentence that names the problem of the manifest `text`,
/// which failed at `stage` with toml's `message` at `span`. A syntax
/// problem is named by its code alone. A schema problem is named by the
/// key path of the deepest value whose span holds the start of `span`,
/// when there is one, and by its code.
pub(super) fn sentence(
    text: &str,
    stage: Stage,
    message: &str,
    span: Option<&Range<usize>>,
) -> String {
    let Stage::Schema = stage else {
        return "is not valid TOML (toml::syntax)".to_owned();
    };
    let subject = span
        .and_then(|span| key_path(text, span.start))
        .map_or_else(|| "the manifest".to_owned(), |path| format!("`{path}`"));
    match Kind::of(message) {
        Kind::InvalidType => {
            format!("{subject} holds a value of the wrong type (toml::invalid_type)")
        }
        Kind::InvalidValue => {
            format!("{subject} holds a value that the key does not take (toml::invalid_value)")
        }
        Kind::InvalidLength => {
            format!("{subject} holds the wrong number of items (toml::invalid_length)")
        }
        Kind::UnknownVariant => format!(
            "{subject} holds a value that is not one of the key's choices (toml::unknown_variant)"
        ),
        Kind::MissingField(Some(name)) => {
            format!("{subject} lacks the key `{name}` (toml::missing_field)")
        }
        Kind::MissingField(None) => {
            format!("{subject} lacks a key that it needs (toml::missing_field)")
        }
        Kind::DuplicateField => format!("{subject} sets one key twice (toml::duplicate_field)"),
        Kind::Other => format!("{subject} does not match the manifest schema (toml::schema)"),
    }
}

/// Returns the key path, such as `processes.web.argv[1]`, of the deepest
/// value of `text` whose span holds the byte `at`, or `None` when `text`
/// does not parse as TOML or no value holds it.
fn key_path(text: &str, at: usize) -> Option<String> {
    let table = DeTable::parse(text).ok()?;
    let mut deepest = None;
    walk_table(table.get_ref(), &mut Vec::new(), at, &mut deepest);
    deepest.map(|parts: Vec<String>| join(&parts))
}

/// Visits each value of `table`, under the key path `path`, and keeps in
/// `deepest` the longest path whose value's span holds `at`.
fn walk_table(
    table: &DeTable<'_>,
    path: &mut Vec<String>,
    at: usize,
    deepest: &mut Option<Vec<String>>,
) {
    for (key, value) in table {
        path.push(key_part(key.get_ref()));
        walk_value(value, path, at, deepest);
        path.pop();
    }
}

/// Visits `value`, at the key path `path`, and its items or keys.
fn walk_value(
    value: &Spanned<DeValue<'_>>,
    path: &mut Vec<String>,
    at: usize,
    deepest: &mut Option<Vec<String>>,
) {
    let span = value.span();
    let holds = span.contains(&at) || span.start == at;
    if holds && deepest.as_ref().is_none_or(|kept| kept.len() < path.len()) {
        *deepest = Some(path.clone());
    }
    match value.get_ref() {
        DeValue::Table(table) => walk_table(table, path, at, deepest),
        DeValue::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                path.push(format!("[{index}]"));
                walk_value(item, path, at, deepest);
                path.pop();
            }
        }
        DeValue::String(_)
        | DeValue::Integer(_)
        | DeValue::Float(_)
        | DeValue::Boolean(_)
        | DeValue::Datetime(_) => {}
    }
}

/// The part of a key path that stands for a key that the sentence leaves
/// out.
const UNNAMED_KEY: &str = "<a key that is not a name>";

/// The most bytes of a key that a key path quotes.
const MOST_KEY_BYTES: usize = 64;

/// Returns `key` as a part of a key path: bare when TOML would write it
/// bare, in double quotes when it holds only letters, digits, '.', '-',
/// '_' and '/', as a `<checkout>/<unit>` key does, and [`UNNAMED_KEY`]
/// when it holds any other character or more than 64 bytes. A key with a
/// ':', an '@' or a space can be a URL, a 1Password reference or a token
/// written where a name belongs, so it is never quoted.
fn key_part(key: &str) -> String {
    let named = !key.is_empty()
        && key.len() <= MOST_KEY_BYTES
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'/'));
    if !named {
        UNNAMED_KEY.to_owned()
    } else if is_bare_key(key) {
        key.to_owned()
    } else {
        format!("\"{key}\"")
    }
}

/// Joins the parts of a key path, with `.` before each key but the first
/// and nothing before an index.
fn join(parts: &[String]) -> String {
    let mut path = String::new();
    for part in parts {
        if !path.is_empty() && !part.starts_with('[') {
            path.push('.');
        }
        path.push_str(part);
    }
    path
}
