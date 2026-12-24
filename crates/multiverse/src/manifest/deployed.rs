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

use super::{Errors, Manifest, ManifestError, ManifestProblem, Process};
use crate::mirror::RepoOrigin;
use crate::name::{is_quotable, is_unit_name, quoted};
use crate::printable::in_quotes;
use crate::repo_url::RepoUrlError;

#[cfg(test)]
mod tests;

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

/// Checks each raw table of `raw`, and returns them by folder.
///
/// # Errors
///
/// Returns [`ManifestProblem::Invalid`] on the line of the value that is
/// refused, as the module docs list them, and for two tables that give
/// one consumer's variable a value.
pub(super) fn check_deployed(
    errors: &Errors<'_>,
    raw: &BTreeMap<Spanned<String>, RawDeployed>,
) -> Result<BTreeMap<String, Deployed>, ManifestError> {
    let mut tables = BTreeMap::new();
    let mut given: BTreeMap<(String, starmap::Name), String> = BTreeMap::new();
    for (folder, table) in raw {
        let deployed = check_table(errors, folder, table)?;
        for (consumer, variables) in &deployed.consumers {
            for variable in variables.keys() {
                let key = (consumer.clone(), variable.clone());
                if let Some(other) = given.insert(key, deployed.folder.clone()) {
                    return Err(errors.invalid(
                        &folder.span(),
                        format!(
                            "{} and {} both give {} of {consumer_q} a value, and one table gives it",
                            table_name(&other),
                            table_name(&deployed.folder),
                            quoted(variable.as_str()),
                        consumer_q = consumer_shown(consumer)
                        ),
                    ));
                }
            }
        }
        tables.insert(deployed.folder.clone(), deployed);
    }
    Ok(tables)
}

/// Checks the raw table `table` of the folder `folder`.
fn check_table(
    errors: &Errors<'_>,
    folder: &Spanned<String>,
    table: &RawDeployed,
) -> Result<Deployed, ManifestError> {
    let name = folder.get_ref();
    if !is_folder(name) {
        // The name is left out, because a name that holds a ':', an '@'
        // or a '/' can be a URL or a secret reference written where a
        // folder belongs.
        return Err(errors.invalid(
            &folder.span(),
            "the [deployed.*] table on this line does not name a checkout folder, which holds 1 to 100 letters, digits, '.', '-' and '_' and is not `.` or `..`".to_owned(),
        ));
    }
    let repo = table
        .repo
        .as_ref()
        .map(|repo| {
            let refuse = |reason: &str| {
                errors.invalid(
                    &repo.span(),
                    format!("the repo of {} {reason}", table_name(name)),
                )
            };
            RepoOrigin::parse(repo.get_ref()).map_err(|refusal| {
                if refusal == RepoUrlError::Host {
                    return errors.invalid(
                        &repo.span(),
                        format!(
                            "the `repo` key of `{}` names a host that mxv does not take; write the host in ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone",
                            table_name(name)
                        ),
                    );
                }
                refuse(match refusal {
                    RepoUrlError::Query => {
                        "holds a query or a fragment, which can carry a credential, and a credential goes in a `secret` entry"
                    }
                    RepoUrlError::UserInfo => {
                        "holds a user name or a password, and a credential goes in a `secret` entry"
                    }
                    RepoUrlError::Scheme => "names a scheme that mxv does not fetch from",
                    RepoUrlError::Option
                    | RepoUrlError::Malformed
                    | RepoUrlError::Character
                    | RepoUrlError::Port
                    | RepoUrlError::Host => "is not a repository origin",
                })
            })
        })
        .transpose()?;
    let url = table
        .url
        .as_ref()
        .map(|url| {
            url.get_ref().parse::<DeployedUrl>().map_err(|reason| {
                errors.invalid(
                    &url.span(),
                    format!("the url of {} {reason}", table_name(name)),
                )
            })
        })
        .transpose()?;
    let mut consumers = BTreeMap::new();
    for (consumer, variables) in &table.consumers {
        let key = consumer.get_ref();
        if !is_consumer(key) {
            return Err(errors.invalid(
                &consumer.span(),
                format!(
                    "the consumer {key_q} of {} is not `<checkout>/<unit>` or a unit name",
                    table_name(name),
                    key_q = consumer_shown(key)
                ),
            ));
        }
        let mut values = BTreeMap::new();
        for (variable, value) in variables {
            let refuse = |reason: String| {
                errors.invalid(
                    &value.span(),
                    format!(
                        "{} of {key_q} in {} {reason}",
                        quoted(variable.get_ref()),
                        table_name(name),
                        key_q = consumer_shown(key)
                    ),
                )
            };
            let Ok(parsed) = variable.get_ref().parse::<starmap::Name>() else {
                return Err(refuse("is not a variable name".to_owned()));
            };
            let checked = match (&value.get_ref().url, &value.get_ref().secret) {
                (Some(url), None) => ConsumerValue::Url(
                    url.parse()
                        .map_err(|reason| refuse(format!("has a url that {reason}")))?,
                ),
                (None, Some(secret)) => ConsumerValue::Secret(secret.parse().map_err(|_| {
                    refuse(
                        "has a secret that is not a 1Password reference, such as `op://vault/item/field`"
                            .to_owned(),
                    )
                })?),
                _ => {
                    return Err(refuse("takes exactly one of `url` and `secret`".to_owned()));
                }
            };
            values.insert(parsed, checked);
        }
        consumers.insert(key.clone(), values);
    }
    Ok(Deployed {
        folder: name.clone(),
        repo,
        url,
        consumers,
        file: errors.path.to_path_buf(),
        line: errors.line(&folder.span()),
    })
}

/// The most bytes of a checkout's folder.
const MOST_FOLDER_BYTES: usize = 100;

/// Reports whether `name` can be a checkout's folder: 1 to 100 ASCII
/// letters, digits, '.', '-' and '_', and not `.` or `..`, the names that
/// mxv gives the checkouts of a repository. A folder with any other
/// character, such as a ':' or an '@', can be a secret reference or a URL
/// with a password written where a folder belongs, so it is refused before
/// a message, a warning or `mxv status` could print it.
pub(super) fn is_folder(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MOST_FOLDER_BYTES
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// Returns the table of the folder `folder` as a message names it:
/// `[deployed.<folder>]` when [`is_quotable`] holds for the folder, and
/// otherwise `a [deployed.*] table`, which the message's line or file
/// locates. Every refusal, warning and note that names a table names it
/// through this function.
pub(crate) fn table_name(folder: &str) -> String {
    if is_quotable(folder) {
        format!("[deployed.{folder}]")
    } else {
        "a [deployed.*] table".to_owned()
    }
}

/// Returns the consumer key `key` as a message quotes it: in backticks
/// when it is a unit name or `<checkout>/<unit>` whose checkout and unit
/// are each [`is_quotable`], and otherwise as `(not quoted)`.
pub(crate) fn consumer_shown(key: &str) -> String {
    let plain = key.split_once('/').map_or_else(
        || is_quotable(key),
        |(checkout, unit)| is_quotable(checkout) && is_quotable(unit),
    );
    if plain {
        format!("`{key}`")
    } else {
        quoted(key).to_string()
    }
}

/// Reports whether `key` names a consumer: `<checkout>/<unit>` or a unit
/// name.
fn is_consumer(key: &str) -> bool {
    match key.split_once('/') {
        Some((checkout, unit)) => is_folder(checkout) && is_unit_name(unit),
        None => is_unit_name(key),
    }
}

/// Checks that no table of `manifest` names the folder of one of
/// `checkouts`, the folders of the workspace's checkouts.
///
/// # Errors
///
/// Returns [`ManifestProblem::Invalid`] on the line of the first table
/// whose folder the workspace has a checkout of.
pub(crate) fn check_folders(
    manifest: &Manifest,
    checkouts: &[String],
) -> Result<(), ManifestError> {
    match manifest
        .deployed
        .values()
        .find(|deployed| checkouts.contains(&deployed.folder))
    {
        Some(deployed) => Err(ManifestError {
            path: deployed.file.clone(),
            line: Some(deployed.line),
            problem: ManifestProblem::Invalid {
                message: format!(
                    "{} marks the folder {folder} as deployed, and the workspace has the checkout {folder}; remove the table to use the checkout, or remove the checkout to use the deployed provider",
                    table_name(&deployed.folder),
                    folder = quoted(&deployed.folder)
                ),
            },
        }),
        None => Ok(()),
    }
}

/// Adds a warning to `manifest`, a workspace's manifest whose checkouts
/// are the `(folder, path)` pairs `checkouts`, for each `consumers` key of
/// a deployed table that names no process, because mxv never matches such
/// an entry. A process that runs in a checkout is named
/// `<checkout>/<process>`, and any other process by its bare name, as
/// [`crate::phase_plan`] names a consumer. In a workspace of one checkout
/// a relative `cwd` runs in the checkout, so every process of the
/// workspace manifest is named `<checkout>/<process>` there.
pub(crate) fn warn_unknown_consumers(manifest: &mut Manifest, checkouts: &[(String, PathBuf)]) {
    let keys: Vec<String> = manifest
        .processes
        .iter()
        .map(|(name, process)| consumer_key(name, process, checkouts))
        .collect();
    let mut warnings = Vec::new();
    for deployed in manifest.deployed.values() {
        for consumer in deployed.consumers.keys() {
            if keys.contains(consumer) {
                continue;
            }
            let unit = consumer
                .rsplit_once('/')
                .map_or(consumer.as_str(), |(_, unit)| unit);
            let hint = keys
                .iter()
                .find(|key| key.rsplit_once('/').map_or(key.as_str(), |(_, own)| own) == unit)
                .map_or_else(String::new, |key| {
                    format!(
                        "; write it {key_q} to name that process",
                        key_q = consumer_shown(key)
                    )
                });
            warnings.push(format!(
                "{}:{}: the consumer {consumer_q} of {} names no process of the workspace, so mxv uses none of its entries{hint}",
                in_quotes(&deployed.file.display()),
                deployed.line,
                table_name(&deployed.folder),
            consumer_q = consumer_shown(consumer)
            ));
        }
    }
    manifest.warnings.extend(warnings);
}

/// Returns the consumer key of the process `name`: `<checkout>/<name>`,
/// without the checkout's prefix when there are several, when its `cwd`
/// lies in one of `checkouts`, and otherwise `name`.
fn consumer_key(name: &str, process: &Process, checkouts: &[(String, PathBuf)]) -> String {
    let own = if process.cwd.is_absolute() {
        let cwd = crate::phase_plan::lexical(&process.cwd);
        checkouts
            .iter()
            .find(|(_, path)| cwd.starts_with(crate::phase_plan::lexical(path)))
    } else {
        checkouts.first()
    };
    match own {
        Some((folder, _)) if checkouts.len() > 1 => format!(
            "{folder}/{}",
            name.strip_prefix(&format!("{}-", crate::lookup::checkout_prefix(folder)))
                .unwrap_or(name)
        ),
        Some((folder, _)) => format!("{folder}/{name}"),
        None => name.to_owned(),
    }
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
