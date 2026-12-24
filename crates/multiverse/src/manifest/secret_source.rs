//! The `[secrets.<NAME>]` tables of a manifest. A table either declares a
//! credential with the `check` command that uses it and the `sign_in`
//! command line that obtains it, or names the `source` that supplies the
//! variable `<NAME>`, which a unit's starmap file declares
//! `source = "secret"`:
//!
//! ```toml
//! [secrets.GH_TOKEN]
//! source = "github-login"        # `gh auth token`; `host` defaults to github.com
//!
//! [secrets.AWS_SESSION_TOKEN]
//! source = "aws-profile"         # `aws configure export-credentials`
//! profile = "deploy"
//!
//! [secrets.NPM_TOKEN]
//! source = "env"                 # `variable` defaults to the table's name
//! ```
//!
//! An `aws-profile` table named `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`
//! or `AWS_SESSION_TOKEN` takes the credential's field of that name, and
//! any other names one with `field`. A table with a source takes no `check`
//! or `sign_in`, because mxv checks each source with a fixed command of its
//! own, which [`HostSource::check`] and [`HostSource::sign_in`] return.
//! A `host` or `profile` holds only letters, digits, '.', '-' and, for a
//! profile, '_', so it cannot become a flag or hide text in a message. An
//! `env` source may not name a variable that mxv keeps for itself: one
//! that phase sets for every process, one that `op` reads, or one whose
//! name starts with `MXV_`.

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

use super::{Command, CommandKey, Errors, ManifestError};
use crate::name::{is_unit_name, quoted};
use crate::needs::Holder;

#[cfg(test)]
mod tests;

/// A credential that a workspace's work needs, declared under
/// `[secrets.<name>]`. The manifest holds no value: it holds the command
/// that uses the credential and the command that obtains it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Secret {
    /// A command that uses the credential for real, such as `aws sts
    /// get-caller-identity` or `op item list` of the vault that holds the
    /// item. It succeeds when the credential works. mxv discards its
    /// output, because a check such as `op read` prints the value.
    pub check: Command,
    /// The full command line the person runs to sign in, such as
    /// `aws sso login --profile work`.
    pub sign_in: String,
}

/// Where the host gives mxv the value of a secret variable, as a
/// `[secrets.<NAME>]` table's `source` names it. It holds no value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum HostSource {
    /// The token of the GitHub CLI's login for `host`, which
    /// `gh auth token --hostname <host>` prints.
    GithubLogin {
        /// The GitHub host, such as `github.com`.
        host: String,
    },
    /// One field of the credentials of an AWS CLI profile, which
    /// `aws configure export-credentials --profile <profile> --format
    /// process` prints as JSON.
    AwsProfile {
        /// The profile's name.
        profile: String,
        /// The field that the variable takes.
        field: AwsField,
    },
    /// A variable of the environment that mxv runs in.
    Env {
        /// The variable's name.
        variable: String,
    },
}

/// A field of the credentials that `aws configure export-credentials`
/// prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum AwsField {
    /// `AccessKeyId`, which `AWS_ACCESS_KEY_ID` takes.
    AccessKeyId,
    /// `SecretAccessKey`, which `AWS_SECRET_ACCESS_KEY` takes.
    SecretAccessKey,
    /// `SessionToken`, which `AWS_SESSION_TOKEN` takes. Only temporary
    /// credentials have one.
    SessionToken,
}

/// The store of [`HostSource::GithubLogin`] in a secret grant.
pub const GITHUB_LOGIN: &str = "github-login";

/// The store of [`HostSource::AwsProfile`] in a secret grant.
pub const AWS_PROFILE: &str = "aws-profile";

/// The store of [`HostSource::Env`] in a secret grant.
pub const ENV: &str = "env";

/// The variables whose token `gh` uses in place of a stored login, which
/// [`HostSource::withheld_variables`] keeps from it.
const GH_TOKEN_VARIABLES: [&str; 4] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// The fields of [`AwsField`], with the JSON key and the variable name
/// that take each.
const AWS_FIELDS: [(AwsField, &str, &str); 3] = [
    (AwsField::AccessKeyId, "AccessKeyId", "AWS_ACCESS_KEY_ID"),
    (
        AwsField::SecretAccessKey,
        "SecretAccessKey",
        "AWS_SECRET_ACCESS_KEY",
    ),
    (AwsField::SessionToken, "SessionToken", "AWS_SESSION_TOKEN"),
];

impl AwsField {
    /// Returns the key of the field in the JSON that `aws configure
    /// export-credentials` prints, such as `SessionToken`.
    #[must_use]
    pub fn key(self) -> &'static str {
        AWS_FIELDS
            .iter()
            .find(|(field, _, _)| *field == self)
            .map_or("", |(_, key, _)| key)
    }

    /// Returns the field that the variable `name` takes by its name, or
    /// `None` when it names none.
    fn of_variable(name: &str) -> Option<Self> {
        AWS_FIELDS
            .iter()
            .find(|(_, _, variable)| *variable == name)
            .map(|(field, _, _)| *field)
    }

    /// Returns the field whose JSON key is `key`, or `None`.
    fn of_key(key: &str) -> Option<Self> {
        AWS_FIELDS
            .iter()
            .find(|(_, known, _)| *known == key)
            .map(|(field, _, _)| *field)
    }

    /// Returns the field in words, such as `session token`.
    #[must_use]
    pub fn described(self) -> &'static str {
        match self {
            Self::AccessKeyId => "access key id",
            Self::SecretAccessKey => "secret access key",
            Self::SessionToken => "session token",
        }
    }
}

impl HostSource {
    /// Returns the store that a secret grant names for the source:
    /// `github-login`, `aws-profile` or `env`.
    #[must_use]
    pub fn store(&self) -> &'static str {
        match self {
            Self::GithubLogin { .. } => GITHUB_LOGIN,
            Self::AwsProfile { .. } => AWS_PROFILE,
            Self::Env { .. } => ENV,
        }
    }

    /// Returns the reference that a secret grant names for the source:
    /// the host, the variable, or the profile with the field it gives, such
    /// as `deploy#SecretAccessKey`, so a grant of one field covers no
    /// other. A profile holds no `#`, so the reference reads one way.
    #[must_use]
    pub fn reference(&self) -> Cow<'_, str> {
        match self {
            Self::AwsProfile { profile, field } => Cow::Owned(format!("{profile}#{}", field.key())),
            Self::GithubLogin { .. } | Self::Env { .. } => Cow::Borrowed(self.reads()),
        }
    }

    /// Returns the host, the profile or the variable that the source reads.
    #[must_use]
    pub fn reads(&self) -> &str {
        match self {
            Self::GithubLogin { host } => host,
            Self::AwsProfile { profile, .. } => profile,
            Self::Env { variable } => variable,
        }
    }

    /// Returns where the source reads, in words that hold no value, such
    /// as `your GitHub login for github.com`.
    #[must_use]
    pub fn described(&self) -> String {
        match self {
            Self::GithubLogin { host } => format!("your GitHub login for {host}"),
            Self::AwsProfile { profile, .. } => format!("the AWS profile {profile}"),
            Self::Env { variable } => {
                format!("the variable {variable} of the environment mxv runs in")
            }
        }
    }

    /// Returns the program and arguments that print the value, or `None`
    /// for a variable of mxv's environment.
    #[must_use]
    pub fn read_words(&self) -> Option<Vec<String>> {
        let words: &[&str] = match self {
            Self::GithubLogin { host } => &["gh", "auth", "token", "--hostname", host],
            Self::AwsProfile { profile, .. } => &[
                "aws",
                "configure",
                "export-credentials",
                "--profile",
                profile,
                "--format",
                "process",
            ],
            Self::Env { .. } => return None,
        };
        Some(words.iter().map(|word| (*word).to_owned()).collect())
    }

    /// Returns the command that reads the value, as a person knows it,
    /// such as `gh auth token`, or `None` for a variable.
    #[must_use]
    pub fn read_command(&self) -> Option<&'static str> {
        match self {
            Self::GithubLogin { .. } => Some("gh auth token"),
            Self::AwsProfile { .. } => Some("aws configure export-credentials"),
            Self::Env { .. } => None,
        }
    }

    /// Returns the program that reads the value and the tool it belongs
    /// to, such as `gh` and `the GitHub CLI`, or `None` for a variable.
    #[must_use]
    pub fn program(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::GithubLogin { .. } => Some(("gh", "the GitHub CLI")),
            Self::AwsProfile { .. } => Some(("aws", "the AWS CLI")),
            Self::Env { .. } => None,
        }
    }

    /// Returns the variables that the program of the source never
    /// receives. `gh auth token` and `gh auth status` print or check a
    /// token from `GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN` or
    /// `GITHUB_ENTERPRISE_TOKEN` in place of a stored login, the enterprise
    /// ones for any host other than github.com, so a `github-login` source
    /// withholds them and reads only the login that `gh auth login` stored.
    /// An `env` source is the way to pass a token from the environment.
    #[must_use]
    pub fn withheld_variables(&self) -> &'static [&'static str] {
        match self {
            Self::GithubLogin { .. } => &GH_TOKEN_VARIABLES,
            Self::AwsProfile { .. } | Self::Env { .. } => &[],
        }
    }

    /// Returns mxv's own check of the source, which uses the credential
    /// and succeeds when it works, or `None` for a variable, whose check
    /// is whether it is set.
    #[must_use]
    pub fn check(&self) -> Option<Command> {
        let words: &[&str] = match self {
            Self::GithubLogin { host } => &["gh", "auth", "status", "--hostname", host],
            Self::AwsProfile { profile, .. } => {
                &["aws", "sts", "get-caller-identity", "--profile", profile]
            }
            Self::Env { .. } => return None,
        };
        Command::new(words.iter().map(|word| (*word).to_owned()).collect()).ok()
    }

    /// Returns mxv's own command line that signs in to the source, or
    /// `None` for a variable, which a person sets in their shell. It holds
    /// only a host or profile of plain text, so mxv may print it.
    #[must_use]
    pub fn sign_in(&self) -> Option<String> {
        match self {
            Self::GithubLogin { host } => Some(format!("gh auth login --hostname {host}")),
            Self::AwsProfile { profile, .. } => Some(format!("aws sso login --profile {profile}")),
            Self::Env { .. } => None,
        }
    }
}

/// One secret as TOML holds it: a check and a sign-in, or a source with
/// the keys of that source.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawSecret {
    /// The command that uses the credential and succeeds when it works, one
    /// string for each word. Not empty, and only with `sign_in`.
    #[schemars(with = "Option<Vec<String>>")]
    check: Option<Spanned<Vec<String>>>,
    /// The command line that a person runs to sign in. Only with `check`.
    #[schemars(with = "Option<String>")]
    sign_in: Option<Spanned<String>>,
    /// Where mxv reads the secret: "github-login", "aws-profile" or "env".
    /// Not with `check` or `sign_in`.
    #[schemars(with = "Option<String>")]
    source: Option<Spanned<String>>,
    /// The GitHub host of a github-login source. The default is github.com.
    #[schemars(with = "Option<String>")]
    host: Option<Spanned<String>>,
    /// The AWS profile, which an aws-profile source needs: 1 to 64 letters,
    /// digits, '.', '-' and '_'.
    #[schemars(with = "Option<String>")]
    profile: Option<Spanned<String>>,
    /// What an aws-profile source gives: "AccessKeyId", "SecretAccessKey"
    /// or "SessionToken". It may be absent when the table is named
    /// AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY or AWS_SESSION_TOKEN.
    #[schemars(with = "Option<String>")]
    field: Option<Spanned<String>>,
    /// The variable of mxv's own environment that an env source reads. The
    /// default is the table's name. Not PATH or HOME, and none that starts
    /// with OP_ or MXV_.
    #[schemars(with = "Option<String>")]
    variable: Option<Spanned<String>>,
}

/// The secrets of one manifest: the tables with a check and a sign-in, by
/// name, and the tables with a source, by name under
/// [`Holder::Workspace`], or no holder when the manifest has none.
pub(super) type Checked = (
    BTreeMap<String, Secret>,
    BTreeMap<Holder, BTreeMap<String, HostSource>>,
);

/// Checks each raw secret, and returns them by name.
pub(super) fn check_secrets(
    errors: &Errors<'_>,
    raw: &BTreeMap<Spanned<String>, RawSecret>,
) -> Result<Checked, ManifestError> {
    let mut secrets = BTreeMap::new();
    let mut sources = BTreeMap::new();
    for (name, raw_secret) in raw {
        if !is_unit_name(name.get_ref()) {
            return Err(errors.invalid(
                &name.span(),
                format!(
                    "{secret_q} is not a secret name, which holds 1 to 64 letters, digits, '-' and '_'",
                    secret_q = quoted(name.get_ref())
                ),
            ));
        }
        let secret = name.get_ref().clone();
        match &raw_secret.source {
            Some(source) => {
                sources.insert(secret, check_source(errors, name, source, raw_secret)?);
            }
            None => {
                secrets.insert(secret, check_commands(errors, name, raw_secret)?);
            }
        }
    }
    let held = (!sources.is_empty()).then_some((Holder::Workspace, sources));
    Ok((secrets, held.into_iter().collect()))
}

/// Checks one raw secret without a source, and returns it.
fn check_commands(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    raw: &RawSecret,
) -> Result<Secret, ManifestError> {
    let secret = name.get_ref();
    if let Some((key, span)) = [
        ("host", raw.host.as_ref().map(Spanned::span)),
        ("profile", raw.profile.as_ref().map(Spanned::span)),
        ("field", raw.field.as_ref().map(Spanned::span)),
        ("variable", raw.variable.as_ref().map(Spanned::span)),
    ]
    .into_iter()
    .find_map(|(key, span)| Some((key, span?)))
    {
        return Err(errors.invalid(
            &span,
            format!(
                "the secret {secret_q} has a {key} but no source, which a {key} belongs to",
                secret_q = quoted(secret)
            ),
        ));
    }
    let (Some(check), Some(sign_in)) = (&raw.check, &raw.sign_in) else {
        return Err(errors.invalid(
            &name.span(),
            format!(
                "the secret {secret_q} needs a check and a sign_in, or a source",
                secret_q = quoted(secret)
            ),
        ));
    };
    let check_command = Command::new(check.get_ref().clone()).map_err(|bad| {
        errors.invalid(
            &check.span(),
            bad.sentence(&format!("the secret {}", quoted(secret)), CommandKey::Check),
        )
    })?;
    if sign_in.get_ref().trim().is_empty() {
        return Err(errors.invalid(
            &sign_in.span(),
            format!("the secret {secret_q} has an empty sign_in, which needs the command line to sign in", secret_q = quoted(secret)),
        ));
    }
    // mxv prints a sign_in only when `Approvals::covers` matches the secret
    // and its current check and sign_in, so only text a person approved.
    // `sign_in_problem` keeps out what hides or reorders that line, and the
    // line in the manifest, or opens a gap that moves text out of sight.
    if let Some(problem) = crate::preflight::sign_in_problem(sign_in.get_ref()) {
        return Err(errors.invalid(
            &sign_in.span(),
            format!(
                "the sign_in of the secret {secret_q} holds {problem}",
                secret_q = quoted(secret)
            ),
        ));
    }
    Ok(Secret {
        check: check_command,
        sign_in: sign_in.get_ref().clone(),
    })
}

/// Checks the source `source` of the raw secret `raw`, named `name`, and
/// returns it.
fn check_source(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    source: &Spanned<String>,
    raw: &RawSecret,
) -> Result<HostSource, ManifestError> {
    let secret = name.get_ref();
    let allowed: &[&str] = match source.get_ref().as_str() {
        GITHUB_LOGIN => &["host"],
        AWS_PROFILE => &["profile", "field"],
        ENV => &["variable"],
        _ => {
            return Err(errors.invalid(
                &source.span(),
                format!(
                    "the source of the secret {secret} is not one of github-login, aws-profile and env"
                ),
            ));
        }
    };
    let keys = [
        ("check", raw.check.as_ref().map(Spanned::span)),
        ("sign_in", raw.sign_in.as_ref().map(Spanned::span)),
        ("host", raw.host.as_ref().map(Spanned::span)),
        ("profile", raw.profile.as_ref().map(Spanned::span)),
        ("field", raw.field.as_ref().map(Spanned::span)),
        ("variable", raw.variable.as_ref().map(Spanned::span)),
    ];
    if let Some((key, span)) = keys
        .into_iter()
        .filter(|(key, _)| !allowed.contains(key))
        .find_map(|(key, span)| Some((key, span?)))
    {
        return Err(errors.invalid(
            &span,
            format!(
                "the secret {secret} takes its value from the source {}, which takes no {key}; mxv checks a source with its own command",
                source.get_ref()
            ),
        ));
    }
    match source.get_ref().as_str() {
        GITHUB_LOGIN => {
            let host = plain(errors, secret, raw.host.as_ref(), "host", is_host)?
                .unwrap_or_else(|| "github.com".to_owned());
            Ok(HostSource::GithubLogin { host })
        }
        AWS_PROFILE => {
            let Some(profile) = plain(errors, secret, raw.profile.as_ref(), "profile", is_profile)?
            else {
                return Err(errors.invalid(
                    &name.span(),
                    format!("the secret {secret} reads an AWS profile and names none; add profile = \"<name>\""),
                ));
            };
            let field = match &raw.field {
                Some(field) => AwsField::of_key(field.get_ref()).ok_or_else(|| {
                    errors.invalid(
                        &field.span(),
                        format!("the field of the secret {secret} is not one of AccessKeyId, SecretAccessKey and SessionToken"),
                    )
                })?,
                None => AwsField::of_variable(secret).ok_or_else(|| {
                    errors.invalid(
                        &name.span(),
                        format!("the secret {secret} reads the AWS profile {profile} and names no field; add field = \"AccessKeyId\", \"SecretAccessKey\" or \"SessionToken\", or name the table AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY or AWS_SESSION_TOKEN"),
                    )
                })?,
            };
            Ok(HostSource::AwsProfile { profile, field })
        }
        _ => {
            let (variable, span) = raw.variable.as_ref().map_or_else(
                || (secret.clone(), name.span()),
                |variable| (variable.get_ref().clone(), variable.span()),
            );
            if !is_variable_name(&variable) {
                return Err(errors.invalid(
                    &span,
                    format!(
                        "the secret {secret} takes the variable {}, which is not a variable name of letters, digits and '_'",
                        quoted(&variable)
                    ),
                ));
            }
            if kept_by_mxv(&variable) {
                return Err(errors.invalid(
                    &span,
                    format!("the secret {secret} takes the variable {variable}, which mxv keeps for itself and gives no process"),
                ));
            }
            Ok(HostSource::Env { variable })
        }
    }
}

/// Returns the text of `value`, the key `key` of the secret `secret`, when
/// `rule` admits it, `None` when it is absent, and an error at its line
/// otherwise.
fn plain(
    errors: &Errors<'_>,
    secret: &str,
    value: Option<&Spanned<String>>,
    key: &str,
    rule: fn(&str) -> bool,
) -> Result<Option<String>, ManifestError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if rule(value.get_ref()) {
        return Ok(Some(value.get_ref().clone()));
    }
    Err(errors.invalid(
        &value.span(),
        format!(
            "the {key} of the secret {secret} is {}, and a {key} holds only letters, digits, '.' and '-'{}, starting with a letter or digit",
            quoted(value.get_ref()),
            if key == "profile" { " and '_'" } else { "" }
        ),
    ))
}

/// Reports whether `host` is a host name of 1 to 253 letters, digits, '.'
/// and '-' that starts with a letter or digit.
fn is_host(host: &str) -> bool {
    plain_text(host, 253, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
    })
}

/// Reports whether `profile` is an AWS profile name of 1 to 64 letters,
/// digits, '.', '-' and '_' that starts with a letter or digit.
fn is_profile(profile: &str) -> bool {
    plain_text(profile, 64, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
    })
}

/// Reports whether `text` holds 1 to `most` characters that `allowed`
/// admits, the first a letter or digit.
fn plain_text(text: &str, most: usize, allowed: fn(char) -> bool) -> bool {
    text.len() <= most
        && text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && text.chars().all(allowed)
}

/// Reports whether `name` is a variable name: 1 to 128 letters, digits and
/// '_', not starting with a digit.
fn is_variable_name(name: &str) -> bool {
    name.len() <= 128
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reports whether mxv keeps the variable `name` of its environment for
/// itself, so no `env` source may give it to a process: phase sets it for
/// every process, or its name starts with `OP_`, as every variable that
/// `op` reads does, such as `OP_SERVICE_ACCOUNT_TOKEN` and
/// `OP_CONNECT_TOKEN`, or with `MXV_`.
fn kept_by_mxv(name: &str) -> bool {
    crate::phase_plan::PHASE_SETS.contains(&name)
        || name.starts_with("OP_")
        || name.starts_with("MXV_")
}
