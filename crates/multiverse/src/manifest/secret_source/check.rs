//! Checks a `[secrets.*]` table of a manifest.
//!
//! A `host` or `profile` holds only letters, digits, '.', '-' and, for a
//! profile, '_', so it cannot become a flag or hide text in a message. An
//! `env` source may not name a variable that mxv keeps for itself: one
//! that phase sets for every process, one that `op` reads, or one whose
//! name starts with `MXV_`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

use super::super::{Command, CommandKey, Errors, ManifestError};
use super::{AWS_PROFILE, AwsField, ENV, GITHUB_LOGIN, HostSource, Secret};
use crate::name::{is_unit_name, quoted};
use crate::needs::Holder;

/// One secret as TOML holds it: a check and a sign-in, or a source with
/// the keys of that source.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::manifest) struct RawSecret {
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
pub(in crate::manifest) type Checked = (
    BTreeMap<String, Secret>,
    BTreeMap<Holder, BTreeMap<String, HostSource>>,
);

/// Checks each raw secret, and returns them by name.
pub(in crate::manifest) fn check_secrets(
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
