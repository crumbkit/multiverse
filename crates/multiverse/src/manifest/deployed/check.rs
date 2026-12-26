//! The checks of the `[deployed.<folder>]` tables: the folder, the values and
//! the consumers that a table names, and the words that name each in a
//! message.

use std::collections::BTreeMap;
use std::path::PathBuf;

use toml::Spanned;

use super::{ConsumerValue, Deployed, DeployedUrl, RawDeployed};
use crate::manifest::{Errors, Manifest, ManifestError, ManifestProblem, Process};
use crate::mirror::RepoOrigin;
use crate::name::{is_quotable, is_unit_name, quoted};
use crate::printable::in_quotes;
use crate::repo_url::RepoUrlError;

/// Checks each raw table of `raw`, and returns them by folder.
///
/// # Errors
///
/// Returns [`ManifestProblem::Invalid`] on the line of the value that is
/// refused, as the docs of [`super`] list them, and for two tables that give
/// one consumer's variable a value.
pub(in crate::manifest) fn check_deployed(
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
pub(in crate::manifest) fn is_folder(name: &str) -> bool {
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
        .map(|(name, process)| consumer_key(name.as_str(), process, checkouts))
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
        let cwd = crate::paths::lexical(&process.cwd);
        checkouts
            .iter()
            .find(|(_, path)| cwd.starts_with(crate::paths::lexical(path)))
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
