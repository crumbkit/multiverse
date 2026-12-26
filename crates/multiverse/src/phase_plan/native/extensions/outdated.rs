//! The installed version of an extension, which its control file names, and
//! the warning about one that has a known fault.
//!
//! The file belongs to the PostgreSQL installation. A file that mxv cannot
//! read, or whose version it cannot compare, gives no warning.

use std::collections::BTreeMap;
use std::path::Path;

use crate::host_binary::{BinaryVersion, FoundBinary};
use crate::printable::{in_quotes, path_in_quotes};
use crate::runs::ProcessNote;
use crate::service::Extension;
use crate::store;

/// The most bytes of a control file that mxv reads. pgvector's has about 150,
/// and mxv takes no version from a longer file than this.
const MOST_CONTROL_BYTES: u64 = 64 * 1024;

/// The key of a control file that names the version that `CREATE EXTENSION`
/// installs.
const VERSION_KEY: &str = "default_version";

/// Returns the version of `extension` that its control file at `control`
/// names, when that version has the extension's known fault, and `None` when
/// it has not or mxv cannot tell.
pub(super) fn outdated(extension: Extension, control: &Path) -> Option<BinaryVersion> {
    let bytes = store::read_regular(control, MOST_CONTROL_BYTES)?;
    let text = String::from_utf8_lossy(&bytes);
    let installed = compared(text.lines().filter_map(default_version).next_back()?)?;
    let fixed = compared(extension.fault().fixed_in)?;
    (!installed.at_least(&fixed)).then_some(installed)
}

/// Returns the value between quotes of `line` when it sets [`VERSION_KEY`],
/// as PostgreSQL reads it: the `=` may be missing, and a comment may follow.
fn default_version(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix(VERSION_KEY)?.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    let (value, after) = rest.strip_prefix('\'')?.split_once('\'')?;
    let after = after.trim_start();
    (after.is_empty() || after.starts_with('#')).then_some(value)
}

/// Returns the version `text` when it is numbers between dots alone, such as
/// `0.8.6`, and `None` for any other, which mxv cannot order, such as
/// `0.8.6-dev`.
fn compared(text: &str) -> Option<BinaryVersion> {
    let number =
        |part: &str| part.bytes().all(|byte| byte.is_ascii_digit()) && part.parse::<u32>().is_ok();
    text.split('.')
        .all(number)
        .then(|| BinaryVersion::parse(text))?
}

/// Returns a warning for each extension of `outdated`, whose installed
/// version has a known fault, in the PostgreSQL `postgres`.
pub(in crate::phase_plan) fn notes(
    outdated: &BTreeMap<Extension, BinaryVersion>,
    postgres: &FoundBinary,
) -> Vec<ProcessNote> {
    outdated
        .iter()
        .map(|(extension, installed)| {
            let (product, fault) = (extension.product(), extension.fault());
            ProcessNote::ExtensionOutdated {
                extension: *extension,
                message: format!(
                    "{product} {} of the PostgreSQL {} at {} has a known fault, {}, that a hostile app could use to run code outside the sandbox. {product} {} fixes it: upgrade {product} for that PostgreSQL, and then run `mxv down` and `mxv up`, because an open connection keeps the old library",
                    in_quotes(installed),
                    in_quotes(&postgres.version),
                    path_in_quotes(&postgres.path),
                    fault.name,
                    fault.fixed_in,
                ),
            }
        })
        .collect()
}
