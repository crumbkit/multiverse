//! The `[deployed.<folder>]` tables of a workspace manifest, which mark a
//! provider as deployed: the workspace has no checkout of it, and its
//! consumers reach it at a literal URL and sign in with a secret reference.
//!
//! ```toml
//! [deployed.auth]
//! repo = "github.com/acme/auth"
//! url = "https://auth.staging.acme.example"
//!
//! [deployed.auth.consumers."dispatcher/api"]
//! AUTH_CLIENT_SECRET = { secret = "op://acme-staging/auth-client-dispatcher/credential" }
//!
//! [deployed.auth.consumers."agent/worker"]
//! AUTH_API_URL = { url = "https://auth.staging.acme.example/v2" }
//! ```
//!
//! The table's key is the checkout folder that binds name, such as
//! `app = "auth/api"`. `url` is the URL that every `multiverse/url` bind to
//! a unit of the folder receives. `repo`, when present, is the origin that a
//! need's `repo` must have for a need bind to reach the table; without it,
//! a need whose repository's last name is the folder reaches it. An entry
//! under `consumers."<checkout>/<unit>"` gives one variable of that
//! consumer its own `url`, which wins over the table's, or the `secret`
//! reference of a variable that the consumer's starmap file declares with
//! `source = "secret"`. A unit of the workspace manifest itself is named
//! by its bare name.
//!
//! No URL may carry a credential: a URL with a user name, a password, a
//! query or a fragment is refused, and so is one whose scheme is not `http` or `https`.
//! Only the workspace manifest marks a provider deployed. A checkout's own
//! `mxv.toml` that holds `[deployed.*]` gets a warning, and its tables are
//! dropped, through [`super::Manifest::held_by`]. A workspace that has a
//! checkout of a deployed table's folder is refused by [`check_folders`].
//!
//! The tables hold references and never a value, and mxv reads them each
//! time it reads the manifest, so they keep no state of their own.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

use super::Manifest;
use crate::mirror::RepoOrigin;
use crate::printable::in_quotes;

mod check;
#[cfg(test)]
mod tests;

pub(super) use check::{check_deployed, is_folder};
pub(crate) use check::{check_folders, consumer_shown, table_name, warn_unknown_consumers};

/// The top-level key of the tables.
pub(super) const KEY: &str = "deployed";

/// The most bytes of a deployed URL.
const MOST_URL_BYTES: usize = 2048;

/// One `[deployed.<folder>]` table of a workspace manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Deployed {
    /// The checkout folder that binds name, the table's key.
    pub folder: String,
    /// The origin of the provider's repository, which a need's `repo` is
    /// matched against, or `None` when a need matches by the folder.
    pub repo: Option<RepoOrigin>,
    /// The URL that every `multiverse/url` bind to the folder receives,
    /// unless a consumer's entry gives its own.
    pub url: Option<DeployedUrl>,
    /// Each consumer, as `<checkout>/<unit>` or a bare unit name, with the
    /// value that each of its variables, parsed as a starmap name,
    /// receives.
    pub consumers: BTreeMap<String, BTreeMap<starmap::Name, ConsumerValue>>,
    /// The manifest file that declares the table.
    pub file: PathBuf,
    /// The line, counted from 1, of the table's name.
    pub line: usize,
}

impl Deployed {
    /// Reports whether a need whose repository is `origin` reaches the
    /// table: when the table's `repo` has the same origin key, or when the
    /// table has no `repo` and the origin's last name is the folder.
    #[must_use]
    pub fn matches(&self, origin: &RepoOrigin) -> bool {
        match &self.repo {
            Some(repo) => repo.key() == origin.key(),
            None => origin.folder().as_deref() == Some(self.folder.as_str()),
        }
    }

    /// Returns the URL that `variable` of the first consumer of
    /// `consumers` that has an entry for it receives, or else the table's
    /// URL, or `None` when neither gives one.
    #[must_use]
    pub fn url_for(&self, consumers: &[String], variable: &starmap::Name) -> Option<&DeployedUrl> {
        consumers
            .iter()
            .find_map(
                |consumer| match self.consumers.get(consumer)?.get(variable)? {
                    ConsumerValue::Url(url) => Some(url),
                    ConsumerValue::Secret(_) => None,
                },
            )
            .or(self.url.as_ref())
    }

    /// Returns each URL that the table gives, the table's own first.
    #[must_use]
    pub fn urls(&self) -> Vec<&DeployedUrl> {
        self.url
            .iter()
            .chain(self.consumers.values().flat_map(|variables| {
                variables.values().filter_map(|value| match value {
                    ConsumerValue::Url(url) => Some(url),
                    ConsumerValue::Secret(_) => None,
                })
            }))
            .collect()
    }
}

/// What a consumer's entry gives one variable.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConsumerValue {
    /// The URL that the variable receives in place of the table's.
    Url(DeployedUrl),
    /// The 1Password reference that the secret variable is read from,
    /// parsed once when the manifest is read.
    Secret(starmap::OnePasswordRef),
}

/// A URL of a deployed provider: `http` or `https`, with a host, and with
/// no user name, password, query or fragment, so it never carries a
/// credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployedUrl {
    /// The URL as the manifest writes it.
    text: String,
    /// The byte range of the host in `text`.
    host: std::ops::Range<usize>,
}

impl DeployedUrl {
    /// Returns the URL as the manifest writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns the URL's host, without its port.
    #[must_use]
    pub fn host(&self) -> &str {
        self.text.get(self.host.clone()).unwrap_or_default()
    }
}

impl fmt::Display for DeployedUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl FromStr for DeployedUrl {
    type Err = String;

    /// Parses `text`, and returns why it is refused, in a clause that
    /// quotes no part of it.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() > MOST_URL_BYTES {
            return Err(format!("is longer than {MOST_URL_BYTES} bytes"));
        }
        if text
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err("holds a space or a control character".to_owned());
        }
        let Some(start) = ["http://", "https://"]
            .iter()
            .find_map(|scheme| text.starts_with(scheme).then_some(scheme.len()))
        else {
            return Err("is not an http or https URL".to_owned());
        };
        let rest = text.get(start..).unwrap_or_default();
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = rest.get(..end).unwrap_or_default();
        if authority.contains('@') {
            return Err(
                "holds a user name or a password, and a credential goes in a `secret` entry"
                    .to_owned(),
            );
        }
        if text.contains('?') || text.contains('#') {
            return Err(
                "holds a query or a fragment, which can carry a credential, and a credential goes in a `secret` entry"
                    .to_owned(),
            );
        }
        let host_end = if authority.starts_with('[') {
            authority
                .find(']')
                .map_or(authority.len(), |close| close + 1)
        } else {
            authority.rfind(':').unwrap_or(authority.len())
        };
        if host_end == 0 {
            return Err("names no host".to_owned());
        }
        Ok(Self {
            text: text.to_owned(),
            host: start..start + host_end,
        })
    }
}

/// One `[deployed.<folder>]` table as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawDeployed {
    /// The origin of the provider's repository, such as
    /// "github.com/acme/auth". Without it, a need matches when its
    /// repository has the folder's name.
    #[schemars(with = "Option<String>")]
    repo: Option<Spanned<String>>,
    /// The http or https URL of the provider, without a user name,
    /// password, query or fragment.
    #[schemars(with = "Option<String>")]
    url: Option<Spanned<String>>,
    /// Values for the variables of one process, by `<checkout>/<process>`
    /// and then by variable.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, BTreeMap<String, RawValue>>")]
    consumers: BTreeMap<Spanned<String>, BTreeMap<Spanned<String>, Spanned<RawValue>>>,
}

/// One consumer variable's entry as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawValue {
    /// The variable's own URL, under the rule of the table's `url`. An
    /// entry has this or `secret`, not both.
    url: Option<String>,
    /// The 1Password reference that the variable is read from.
    secret: Option<String>,
}

/// Drops the deployed tables of `manifest`, the workspace manifest at
/// `path`, which is a symbolic link or a hard link of another file, with a
/// warning: a repository may have written such a file, and only the
/// person's own workspace manifest marks a provider as deployed.
pub(crate) fn drop_untrusted(manifest: &mut Manifest, path: &std::path::Path) {
    if manifest.deployed.is_empty() {
        return;
    }
    manifest.deployed.clear();
    manifest.warnings.push(format!(
        "the workspace manifest {} is a symbolic link or a hard link of another file, so mxv ignores its [deployed.*] tables, as it ignores a repository's own; replace the link with a regular file to use them",
        in_quotes(&path.display())
    ));
}

/// Returns the warning that the checkout's own manifest `manifest` holds
/// deployed tables, which mxv drops, or `None` when it holds none.
pub(super) fn dropped_warning(manifest: &Manifest) -> Option<String> {
    let first = manifest.deployed.values().next()?;
    let names: Vec<String> = manifest
        .deployed
        .keys()
        .map(|folder| table_name(folder))
        .collect();
    Some(format!(
        "{}:{}: mxv ignores {}, because only the workspace manifest marks a provider as deployed",
        in_quotes(&first.file.display()),
        first.line,
        names.join(", ")
    ))
}
