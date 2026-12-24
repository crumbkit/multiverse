//! The files that a person or an agent writes for mxv, whose JSON Schemas
//! `mxv schemas list` and `mxv schemas show` serve beside the documents
//! that the commands print.

use crumbkit::help::FileFormat;
use crumbkit::{Call, Document};
use multiverse::ManifestFile;

use crate::config::ConfigFile;

/// The config file, `mxv/config/v1`.
const CONFIG: Document<ConfigFile> = Document::new(
    "mxv",
    "config",
    1,
    "The person's settings file, $XDG_CONFIG_HOME/mxv/config.toml, which names the workspace root, the host ports that mxv up allocates from, and how mxv cleans, archives, reclaims and proxies workspaces.",
);

/// The manifest, `mxv/manifest/v1`.
const MANIFEST: Document<ManifestFile> = Document::new(
    "mxv",
    "manifest",
    1,
    "The manifest mxv.toml at a repository's root, which declares the application's ports, routes, processes, containers, services, tasks, secrets, needs and what it provides.",
);

/// The files whose schemas mxv serves.
pub(crate) const FILE_FORMATS: &[FileFormat] =
    &[FileFormat::new(CONFIG), FileFormat::new(MANIFEST)];

/// Returns `mxv schemas show` of the config file, which reads no file, so it
/// also runs while the config file is refused.
pub(crate) fn show_config() -> Call {
    show(&CONFIG.to_string())
}

/// Returns `mxv schemas show` of the manifest.
pub(crate) fn show_manifest() -> Call {
    show(&MANIFEST.to_string())
}

/// Returns `mxv schemas show` of the document `id`.
fn show(id: &str) -> Call {
    Call::new(&["schemas", "show"]).value("ids", id)
}
