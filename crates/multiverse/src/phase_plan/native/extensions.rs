//! Which extensions the host's PostgreSQL lacks or has in a version with a
//! known fault, and the refusal of a postgres service that names one that it
//! lacks.
//!
//! mxv asks the `initdb` beside `postgres` where that PostgreSQL keeps its
//! files, and looks for the extension's control file there. A lookup that
//! fails refuses nothing and warns of nothing: `mxv-provision` then creates
//! the extension or fails, before any process of the app starts. The
//! `outdated` module reads the version and words the warning.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::{Unrunnable, UnrunnableKind};
use crate::host_binary::{BinaryVersion, FoundBinary, VERSION_SECS};
use crate::manifest::Manifest;
use crate::printable::in_quotes;
use crate::process::read_errors;
use crate::service::{Extension, POSTGRES_APP};

mod outdated;

pub(in crate::phase_plan) use outdated::notes;

/// A data directory that can never exist, because `/dev/null` is no
/// directory. `initdb --show` wants one and creates nothing.
const NO_DATA: &str = "/dev/null/mxv";

/// The start of the line of `initdb --show` that holds the directory of the
/// PostgreSQL's shared files.
const SHARE_PATH: &[u8] = b"share_path=";

/// What a plan found of the extensions that the services name.
#[derive(Debug, Default)]
pub(super) struct Looked {
    /// Each extension that the PostgreSQL lacks, with the control file that
    /// does not exist.
    pub(super) missing: BTreeMap<Extension, PathBuf>,
    /// Each extension whose installed version has a known fault, with that
    /// version.
    pub(super) outdated: BTreeMap<Extension, BinaryVersion>,
    /// Whether `initdb` failed or missed its deadline, so that nothing is
    /// known of the extensions.
    pub(super) unanswered: bool,
}

/// Returns the extensions that the services of `manifest` name.
pub(super) fn named(manifest: &Manifest) -> BTreeSet<Extension> {
    manifest
        .services
        .values()
        .flat_map(|service| service.extensions.iter().copied())
        .collect()
}

/// Looks for the extensions `named` in `postgres`, the server that the plan
/// found. It runs `initdb` in `cwd` with the variables of `env`, as the
/// version was read, and only when `named` holds an extension.
pub(super) fn look(
    named: &BTreeSet<Extension>,
    postgres: &FoundBinary,
    env: &[(String, String)],
    cwd: &Path,
) -> Looked {
    let mut looked = Looked::default();
    if named.is_empty() {
        return looked;
    }
    let Some(share) = share_path(postgres, env, cwd) else {
        looked.unanswered = true;
        return looked;
    };
    for &extension in named {
        let file = format!("{}.control", extension.as_str());
        let control = share.join("extension").join(file);
        if is_missing(&control) {
            looked.missing.insert(extension, control);
        } else if let Some(version) = outdated::outdated(extension, &control) {
            looked.outdated.insert(extension, version);
        }
    }
    looked
}

/// Reports whether nothing is at `path`. A path that cannot be looked at
/// counts as present, because the lookup failed.
fn is_missing(path: &Path) -> bool {
    path.metadata()
        .is_err_and(|error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
}

/// Returns the directory of the shared files of `postgres`, which its
/// `initdb` prints on standard error, or `None` when `initdb` fails or names
/// no absolute directory.
fn share_path(postgres: &FoundBinary, env: &[(String, String)], cwd: &Path) -> Option<PathBuf> {
    let initdb = postgres
        .companions
        .iter()
        .find(|path| path.ends_with("initdb"))?;
    let words = [
        initdb.display().to_string().as_str(),
        "--show",
        "-D",
        NO_DATA,
        "--no-locale",
    ]
    .map(str::to_owned);
    let shown = read_errors(&words, cwd, env, Duration::from_secs(VERSION_SECS))?;
    let path = shown
        .split(|byte| *byte == b'\n')
        .find_map(|line| line.strip_prefix(SHARE_PATH))?;
    let path = Path::new(OsStr::from_bytes(path));
    path.is_absolute().then(|| path.to_path_buf())
}

/// Returns the refusal of the postgres services of `manifest` that name an
/// extension of `missing`, which the server `program` of `version` lacks, or
/// `None` when no service names one. Its message names every such service.
pub(super) fn refusal(
    manifest: &Manifest,
    missing: &BTreeMap<Extension, PathBuf>,
    program: &Path,
    version: &BinaryVersion,
) -> Option<Unrunnable> {
    let lacks: Vec<String> = missing
        .iter()
        .filter_map(|(extension, control)| {
            let services: Vec<String> = manifest
                .services
                .iter()
                .filter(|(_, service)| service.extensions.contains(extension))
                .map(|(name, _)| format!("`{name}`"))
                .collect();
            let names = match services.as_slice() {
                [] => return None,
                [one] => format!("the postgres service {one} names"),
                [first @ .., last] => {
                    format!("the postgres services {} and {last} name", first.join(", "))
                }
            };
            Some(format!(
                "{names} the extension `{}`, and the PostgreSQL {} at {} does not have it: {} does not exist; {}",
                extension.as_str(),
                in_quotes(version),
                in_quotes(&program.display()),
                in_quotes(&control.display()),
                extension.install()
            ))
        })
        .collect();
    (!lacks.is_empty()).then(|| Unrunnable {
        kind: UnrunnableKind::ExtensionMissing,
        unit: Some(POSTGRES_APP.to_owned()),
        message: lacks.join("; "),
    })
}
