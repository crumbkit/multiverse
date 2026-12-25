//! The names of the other manifests that a manifest joins, which its units
//! may refer to.

use std::collections::BTreeMap;

use super::Manifest;
use crate::service::Service;

/// The names of the other manifests that a manifest joins, which its units
/// may refer to, as [`Manifest::parse_joining`] describes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Joined {
    /// The ports of the other manifests.
    pub ports: Vec<String>,
    /// The processes and containers of the other manifests.
    pub units: Vec<String>,
    /// The ports that a process of the other manifests listens on or a
    /// container of them publishes, each with that unit's name.
    pub listened: Vec<(String, String)>,
    /// The folders of the workspace's checkouts, when the manifest is the
    /// workspace manifest of a workspace with several checkouts. Its write
    /// paths are then relative to the workspace's directory, and each
    /// must lie inside one of these folders.
    pub checkouts: Vec<String>,
    /// The services of the other manifests, by name. Services keep their
    /// names when manifests merge.
    pub services: BTreeMap<String, Service>,
}

impl Joined {
    /// Adds the ports, units and services of `manifest`, and the ports
    /// that its units listen on or publish.
    pub fn add(&mut self, manifest: &Manifest) {
        self.add_merged(manifest, &str::to_owned);
    }

    /// Adds the checkout in the folder `folder` of the workspace.
    pub fn add_checkout(&mut self, folder: &str) {
        self.checkouts.push(folder.to_owned());
    }
}
