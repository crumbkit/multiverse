//! Reads one template file, takes the origins from its `[template]` table
//! and takes the table out of its text.

use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use super::TEMPLATE_TABLE;
use crate::error::Error;
use crate::manifest::{MOST_MANIFEST_BYTES, Manifest, ManifestCopy};
use crate::printable::in_quotes;
use crate::store;

/// What a template needs, which mxv says when a `[template]` table is
/// missing or holds anything else.
const SHAPE: &str = "the template needs a top-level [template] table that holds only `origins`, a list of the origin URLs it is for, such as `origins = [\"github.com/acme/app\"]`, and the manifest's own top-level keys, such as `ports`, come before every table";

/// One template file as mxv read it.
pub(super) struct Read {
    /// The file.
    pub(super) path: PathBuf,
    /// The normalised origins that it lists.
    pub(super) keys: Vec<PathBuf>,
    /// Its text without the `[template]` table, with the file's permission
    /// bits.
    pub(super) manifest: ManifestCopy,
}

/// A template that mxv cannot use.
pub(super) struct Fault {
    /// Why, as the error that names the file.
    pub(super) error: Error,
    /// The normalised origins that the template lists, when they can be
    /// read in spite of the fault.
    pub(super) keys: Option<Vec<PathBuf>>,
}

/// A `[template]` table that mxv cannot use.
struct Unlisted {
    /// What is wrong with the table, or with the text that holds it.
    message: String,
    /// The normalised origins that it lists, when each of them names a
    /// repository in spite of that.
    keys: Option<Vec<PathBuf>>,
}

/// Returns `message` as the failure of the template at `path`.
fn invalid(path: &Path, message: impl Into<String>) -> Error {
    Error::TemplateInvalid {
        path: path.to_path_buf(),
        message: message.into(),
    }
}

/// Reads the template at `path`, whose relative local origins are relative
/// to `dir`, and which must lie outside `root`.
pub(super) fn read(path: &Path, dir: &Path, root: &Path) -> Result<Read, Fault> {
    let copy = text(path).map_err(|error| Fault { error, keys: None })?;
    let text = copy.text();
    // The origins are read before anything else is checked, so a template
    // that is meant for the repository fails rather than being skipped.
    let listed = listed(text, dir);
    let readable = match &listed {
        Ok(keys) => Some(keys.clone()),
        Err(unlisted) => unlisted.keys.clone(),
    };
    let known = |error| Fault {
        error,
        keys: readable.clone(),
    };
    Manifest::parse(text, path).map_err(|error| known(invalid(path, error.to_string())))?;
    let keys = listed.map_err(|unlisted| known(invalid(path, unlisted.message)))?;
    let linked = !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file());
    if linked {
        return Err(known(invalid(
            path,
            "the template is a symbolic link, and mxv copies only a template that is a regular file, so no repository can have written it",
        )));
    }
    if path
        .canonicalize()
        .is_ok_and(|resolved| resolved.starts_with(root))
    {
        return Err(known(invalid(
            path,
            format!(
                "the template lies under the root of the workspaces {}, where a checkout could write it",
                in_quotes(&root.display())
            ),
        )));
    }
    let stripped = strip(path, text).map_err(known)?;
    Ok(Read {
        path: path.to_path_buf(),
        keys,
        manifest: copy.with_text(stripped),
    })
}

/// Returns the text of the template at `path`, which must be at most
/// [`MOST_MANIFEST_BYTES`] long, and the permission bits of the file that it
/// opened.
fn text(path: &Path) -> Result<ManifestCopy, Error> {
    let unreadable = |error: io::Error| invalid(path, error.to_string());
    let mut file = store::open(path).map_err(unreadable)?;
    let metadata = file.metadata().map_err(unreadable)?;
    if metadata.len() > MOST_MANIFEST_BYTES {
        return Err(invalid(
            path,
            format!("the template is larger than {MOST_MANIFEST_BYTES} bytes"),
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(unreadable)?;
    Ok(ManifestCopy::read_from(text, &metadata))
}

/// Returns the normalised origins that the `[template]` table of `text`
/// lists, with relative local origins relative to `dir`.
fn listed(text: &str, dir: &Path) -> Result<Vec<PathBuf>, Unlisted> {
    let mut table: toml::Table = text.parse().map_err(|error: toml::de::Error| Unlisted {
        message: in_quotes(error.message().trim()),
        keys: None,
    })?;
    let unshaped = |keys| Unlisted {
        message: SHAPE.to_owned(),
        keys,
    };
    let Some(toml::Value::Table(mut template)) = table.remove(TEMPLATE_TABLE) else {
        return Err(unshaped(None));
    };
    let Some(toml::Value::Array(listed)) = template.remove("origins") else {
        return Err(unshaped(None));
    };
    // serde would read a date without quotation marks as text, so each
    // item is asked whether it is a string.
    let origins: Option<Vec<&str>> = listed
        .iter()
        .map(|item| item.as_str().map(str::trim))
        .collect();
    let Some(origins) = origins else {
        return Err(unshaped(None));
    };
    let keys: Result<Vec<PathBuf>, &str> = origins
        .iter()
        .map(|written| crate::mirror::key(&as_url(written), dir).ok_or(*written))
        .collect();
    if !template.is_empty() || origins.is_empty() || origins.contains(&"") {
        return Err(unshaped(keys.ok()));
    }
    keys.map_err(|written| Unlisted {
        message: format!(
            "the origin {written} of the [template] table names no repository",
            written = in_quotes(&written)
        ),
        keys: None,
    })
}

/// Returns `written`, an origin of a template, as a URL: as it is when it
/// has a scheme, is in git's scp-like form or is an absolute path, and
/// with `https://` in front when it is a host and a path, such as
/// `github.com/acme/app` or `github.com:443/acme/app`.
fn as_url(written: &str) -> String {
    // `host:443/path` names a port, and `host:team/app` is git's
    // scp-like form.
    let scp_like = written.find(':').is_some_and(|colon| {
        let slash = written.find('/');
        let port = written
            .get(colon.saturating_add(1)..slash.unwrap_or(written.len()))
            .is_some_and(|between| {
                !between.is_empty() && between.bytes().all(|byte| byte.is_ascii_digit())
            });
        slash.is_none_or(|slash| colon < slash) && !port
    });
    if written.contains("://") || scp_like || written.starts_with('/') || written.starts_with('.') {
        written.to_owned()
    } else {
        format!("https://{written}")
    }
}

/// Reports whether `line` is the header of the `[template]` table or of a
/// table inside it.
fn is_template_header(line: &str) -> bool {
    let line = line.trim_start();
    line.strip_prefix('[')
        .map(str::trim_start)
        .and_then(|rest| rest.strip_prefix(TEMPLATE_TABLE))
        .map(str::trim_start)
        .is_some_and(|rest| rest.starts_with(']') || rest.starts_with('.'))
}

/// Returns `text`, the template at `path`, without its `[template]` table:
/// each line from the table's header to the next header of another
/// table, except comments and blank lines. The result must hold every other key of `text` and nothing of
/// the table, or the template fails as invalid.
fn strip(path: &Path, text: &str) -> Result<String, Error> {
    let mut kept = String::with_capacity(text.len());
    let mut inside = false;
    let mut found = false;
    for line in text.split_inclusive('\n') {
        if is_template_header(line) {
            inside = true;
            found = true;
            continue;
        }
        if inside && line.trim_start().starts_with('[') {
            inside = false;
        }
        // A comment or a blank line changes no key, so it is kept, as is
        // a comment above the next table's header.
        let trimmed = line.trim_start();
        if !inside || trimmed.is_empty() || trimmed.starts_with('#') {
            kept.push_str(line);
        }
    }
    let unclean = || {
        invalid(
            path,
            "mxv cannot remove the [template] table cleanly; write it as a `[template]` header followed by its `origins` key, with no inline `template = { ... }` form",
        )
    };
    if !found {
        return Err(unclean());
    }
    let mut original: toml::Table = text.parse().map_err(|_| unclean())?;
    original.remove(TEMPLATE_TABLE);
    let stripped: toml::Table = kept.parse().map_err(|_| unclean())?;
    if stripped != original {
        return Err(unclean());
    }
    Ok(kept)
}
