//! Checks the version, the names of the top-level tables, and the names
//! that mxv keeps for its own units and ports.

use super::not_parsed::Stage;
use super::raw::RawManifest;
use super::{Errors, MANIFEST_VERSION, ManifestError, ManifestProblem, deployed, ignored};
use crate::name::{is_quotable, quoted};
use crate::printable::in_quotes;
use crate::service::RESERVED_PREFIX;

/// The top-level keys that mxv reads. [`Manifest::parse`] leaves any other
/// top-level table to the tools that read it.
///
/// [`Manifest::parse`]: super::Manifest::parse
pub(super) const OWN_KEYS: &[&str] = &[
    "version",
    "ports",
    "routes",
    "processes",
    "containers",
    "disposable",
    "clone_on_new",
    "service",
    "tasks",
    "secrets",
    "actions",
    "needs",
    "provides",
    deployed::KEY,
    "workspace",
];

/// The top-level tables of phase, which reads the same `mxv.toml`. mxv
/// never warns about them, except `process`, which phase uses for what
/// mxv calls `processes`. phase's top-level `permissions` is not among
/// them: mxv refuses it, because mxv sandboxes each process by its own
/// `[processes.<name>.permissions]`. `[needs.*]` is mxv's own, which
/// [`crate::needs`] reads.
pub(super) const PHASE_TABLES: &[&str] = &["app", "release", "build", "process"];

/// The spellings that `[needs.<name>]` and `[provides.<name>]` replaced,
/// which [`crate::needs::parse`] refuses with a warning of its own, so the
/// check of top-level tables gives them none.
pub(super) const RENAMED_TABLES: &[&str] = &["wants", "offers"];

/// Checks that no port, process or container of `raw` starts with the
/// prefix that the host keeps for its own names, or with
/// [`RESERVED_PREFIX`].
pub(super) fn check_reserved_names(
    errors: &Errors<'_>,
    raw: &RawManifest,
) -> Result<(), ManifestError> {
    if let Some((name, prefix)) = raw
        .ports
        .iter()
        .chain(raw.processes.keys())
        .chain(raw.containers.keys())
        .find_map(|name| {
            reserved_prefix(name.get_ref(), &errors.names.unit_prefix).map(|prefix| (name, prefix))
        })
    {
        return Err(errors.invalid(&name.span(), reserved_message(name.get_ref(), prefix)));
    }
    Ok(())
}

/// Returns the reserved prefix that `name` starts with: `unit_prefix`, the
/// host's own, or [`RESERVED_PREFIX`], which names the apps and ledger
/// ports that [`crate::Runs`] adds under every host, such as
/// `mxv-aws` and `mxv-provision`.
pub(crate) fn reserved_prefix<'a>(name: &str, unit_prefix: &'a str) -> Option<&'a str> {
    [unit_prefix, RESERVED_PREFIX]
        .into_iter()
        .find(|prefix| name.starts_with(prefix))
}

/// Checks that `raw`'s `version` is 1 or greater and no greater than
/// [`MANIFEST_VERSION`], and that it holds none of the reserved table
/// `actions`.
pub(super) fn check_version_and_reserved(
    errors: &Errors<'_>,
    raw: &RawManifest,
) -> Result<(), ManifestError> {
    if let Some(version) = &raw.version {
        match *version.get_ref() {
            0 => {
                return Err(errors.invalid(
                    &version.span(),
                    "the manifest version must be 1 or greater".to_owned(),
                ));
            }
            found if found > MANIFEST_VERSION => {
                return Err(errors.at(
                    Some(&version.span()),
                    ManifestProblem::Newer { version: found },
                ));
            }
            _ => {}
        }
    }
    if let Some(value) = &raw.actions {
        return Err(errors.at(
            Some(&value.span()),
            ManifestProblem::Reserved {
                section: "actions".to_owned(),
            },
        ));
    }
    Ok(())
}

/// Checks that `text` is valid TOML and that each top-level key that mxv
/// does not read holds a table or an array of tables, such as the `[app]`,
/// `[service.web]` or `[[release]]` of another tool that shares the file,
/// which mxv leaves alone. Any other unknown top-level key fails with
/// [`ManifestProblem::UnknownKey`].
///
/// It returns a warning for each such table whose name is close to one of
/// mxv's own, which [`near_miss`] decides, and for phase's `[process.*]`,
/// so a misspelt table never silently declares nothing.
pub(super) fn check_top_level(
    errors: &Errors<'_>,
    text: &str,
) -> Result<Vec<String>, ManifestError> {
    let table =
        toml::de::DeTable::parse(text).map_err(|error| errors.of_toml(Stage::Syntax, &error))?;
    let mut warnings = Vec::new();
    for (key, value) in table.get_ref() {
        let name = key.get_ref().as_ref();
        if OWN_KEYS.contains(&name) {
            continue;
        }
        if !ignored::holds_tables(value.get_ref()) {
            return Err(errors.at(
                Some(&key.span()),
                ManifestProblem::UnknownKey {
                    key: is_quotable(name).then(|| name.to_owned()),
                },
            ));
        }
        if name == "permissions" {
            return Err(errors.invalid(
                &key.span(),
                "the top-level table `[permissions]` sandboxes nothing, because mxv sandboxes each process on its own; move its keys to `[processes.<name>.permissions]` of each process that should run sandboxed".to_owned(),
            ));
        }
        if let Some(message) = ignored::message(name) {
            warnings.push(format!(
                "{}:{}: {message}",
                in_quotes(&errors.path.display()),
                errors.line(&key.span())
            ));
        }
    }
    Ok(warnings)
}

/// Returns the key of mxv's own that `name` is likely a misspelling of:
/// one that differs from `name` only in case, or by a trailing `s`, or by
/// at most two inserted, deleted or replaced characters.
pub(super) fn near_miss(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    // Other tools keep a `[deploy]` table in the same file, so that one
    // name is not taken to misspell `deployed`.
    if lower == "deploy" {
        return None;
    }
    OWN_KEYS.iter().copied().find(|own| {
        lower == *own
            || format!("{lower}s") == *own
            || lower == format!("{own}s")
            || edit_distance(&lower, own) <= 2
    })
}

/// Returns the number of characters that must be inserted, deleted or
/// replaced to turn `from` into `to`.
fn edit_distance(from: &str, to: &str) -> usize {
    let to: Vec<char> = to.chars().collect();
    // `previous` holds the distances from the characters of `from` read so
    // far to each prefix of `to`.
    let mut previous: Vec<usize> = (0..=to.len()).collect();
    for (row, left) in from.chars().enumerate() {
        let mut current = vec![row.saturating_add(1)];
        for (pair, right) in previous.windows(2).zip(&to) {
            let [diagonal, above] = pair else {
                continue;
            };
            let beside = current.last().copied().unwrap_or(usize::MAX);
            current.push(
                diagonal
                    .saturating_add(usize::from(left != *right))
                    .min(above.saturating_add(1))
                    .min(beside.saturating_add(1)),
            );
        }
        previous = current;
    }
    previous.last().copied().unwrap_or_default()
}

/// Returns the sentence of a process, container or port named `name`,
/// which starts with `prefix`, the prefix that the host keeps for its own
/// names.
pub(crate) fn reserved_message(name: &str, prefix: &str) -> String {
    format!(
        "{name_q} starts with {prefix_q}, which mxv keeps for the apps and ports of the services' backends",
        name_q = quoted(name),
        prefix_q = quoted(prefix)
    )
}
