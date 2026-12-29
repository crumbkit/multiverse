//! The next steps of each [`ProxyFailure`].
//!
//! `mxv proxy start` starts Caddy as the caller's user, as `mxv up` does, so
//! an agent can run it. A step that changes what this machine has or trusts
//! is for a person: a program to install or to stop, a key of mxv's config
//! file that moves the proxy, the certificate authority, and the forwarder,
//! which sudo installs. Its text says what that person allows.

use std::path::Path;

use crumbkit::{Call, Recovery, Then};
use multiverse::ProxyError;

use super::ProxyFailure;
use crate::caller::{FORWARD_ALLOWS, TRUST_ALLOWS, UNFORWARD_ALLOWS};
use crate::calls;
use crate::failures::steps::{Steps, retry_after};
use crate::question::seen;

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &ProxyFailure) -> Steps {
    match failure {
        ProxyFailure::Library(error, words) => library_steps(error, words),
        // `mxv proxy start` starts nothing while no workspace declares a
        // route, and `mxv proxy install` starts the proxy in any case.
        ProxyFailure::NotRunning => asks(&["proxy", "install"]).into(),
        ProxyFailure::TrustNeedsPerson(words) | ProxyFailure::ForwardNeedsPerson(words) => {
            asks(words).into()
        }
        ProxyFailure::CheckFailed { .. } => Steps::from(retry_after(
            "fix each row that is marked missing or failed as its line says, and let a person do what installs or stops a program, sets a key of mxv's config file or needs a password; a person who adds a line to /etc/hosts sends that name to this machine for every program, and a repository's mxv.toml chose the name, in the workspace that the row names",
        ))
        .or(asks(&["proxy", "install"])),
        ProxyFailure::TrustFailed { .. } => asks(&["proxy", "trust"]).into(),
        ProxyFailure::ForwardUnsupported => Recovery::after(
            "use the HTTPS port in each URL, which the command shows",
            Then::Run(Call::new(&["proxy", "status"])),
        )
        .into(),
        ProxyFailure::ForwardHelperMissing(words) => asks_after(
            "install mxv with mxv-forward beside it, as a release has them",
            words,
        )
        .into(),
        ProxyFailure::ForwardFailed { words, .. } => {
            Steps::from(Recovery::Run(Call::new(&["proxy", "check"]))).or(asks_after(
                "fix the cause that sudo or mxv-forward printed above",
                words,
            ))
        }
    }
}

/// Returns the first repair of `error` and the command that then starts the
/// proxy, as a sentence without its full stop, for the warning of a lifecycle
/// verb. When a person makes the repair, that person runs the command too.
pub(super) fn repair(error: &ProxyError) -> String {
    let step = library_steps(error, &["proxy", "start"]).recovery;
    let start = calls::ticked(&Call::new(&["proxy", "start"]));
    if let Recovery::Run(call) = &step {
        return format!("Run {} and then {start}", calls::ticked(call));
    }
    let Recovery::After { repair, .. } = step else {
        return String::new();
    };
    let because = ", because the command";
    let text = match repair.split_once(because) {
        Some((first, why)) => format!("{first} and then run {start}{because}{why}"),
        None => format!("{repair}, and then run {start}"),
    };
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Returns what a person allows with the command `words`.
fn allows(words: &[&str]) -> &'static str {
    match words {
        ["proxy", "forward", "install"] => FORWARD_ALLOWS,
        ["proxy", "forward", ..] => UNFORWARD_ALLOWS,
        _ => TRUST_ALLOWS,
    }
}

/// Returns the step for a person who runs `words`, a command that asks for
/// that person's password.
fn asks(words: &'static [&'static str]) -> Recovery {
    Recovery::after(
        format!(
            "let a person at a terminal answer it, because {}",
            allows(words)
        ),
        Then::Terminal(Call::new(words)),
    )
}

/// Returns the step for a person who makes `repair` and then runs `words`.
fn asks_after(repair: &str, words: &'static [&'static str]) -> Recovery {
    Recovery::after(
        format!(
            "{repair}, and let a person at a terminal answer it, because {}",
            allows(words)
        ),
        Then::Terminal(Call::new(words)),
    )
}

/// Returns the next steps of `error`, which kept the command `words` from
/// running the proxy. Each step ends in that command.
fn library_steps(error: &ProxyError, words: &'static [&'static str]) -> Steps {
    // A person makes the repair, which changes this machine or where the
    // proxy listens.
    let changed = |repair: String| {
        Recovery::after(
            format!(
                "let a person {repair}, because the command then {}",
                match words {
                    ["proxy", "start"] =>
                        "starts the one proxy that serves every workspace of this machine",
                    ["proxy", "install"] =>
                        "starts the one proxy that serves every workspace of this machine, and asks that person to let this machine trust its certificate authority, for every app",
                    _ =>
                        "asks that person to let this machine trust the certificate authority of mxv's proxy, for every app",
                }
            ),
            Then::Terminal(Call::new(words)),
        )
    };
    let fixed = |repair: &str| {
        if matches!(words, ["proxy", "start"]) {
            Recovery::after(repair, Then::Run(Call::new(words)))
        } else {
            asks_after(repair, words)
        }
    };
    let install = "install Caddy 2.8 or later, for example with `brew install caddy`";
    let names = |config: &Path| {
        format!(
            "set `caddy` in {} to the path of a Caddy 2.8 or later",
            seen(config)
        )
    };
    match error {
        ProxyError::PortHeld {
            address,
            key,
            config,
        } => Steps::from(changed(format!(
            "set `{key}` in {} to another loopback address or port",
            seen(config)
        )))
        .or(changed(format!(
            "stop the program that listens on {address}"
        ))),
        // The stop goes through the process and not the admin socket.
        ProxyError::OwnCaddySilent { .. } => Recovery::Run(Call::new(&["proxy", "stop"])).into(),
        // Another address on a port below 1024 is denied too.
        ProxyError::PortDenied { key, config, .. } => changed(format!(
            "set `{key}` in {} to a loopback address with a port from 1024 up",
            seen(config)
        ))
        .into(),
        // mxv looks on PATH only while the config file names no program.
        ProxyError::CaddyMissing {
            named: Some(path),
            config,
            ..
        } => Steps::from(changed(format!(
            "make {} a Caddy 2.8 or later that runs",
            seen(path)
        )))
        .or(changed(names(config))),
        ProxyError::CaddyMissing { config, .. } => {
            Steps::from(changed(install.to_owned())).or(changed(names(config)))
        }
        ProxyError::CaddyTooOld { path, config, .. } => Steps::from(changed(format!(
            "{install} in place of {}",
            seen(path)
        )))
        .or(changed(names(config))),
        ProxyError::SocketPathTooLong { .. } => Recovery::after(
            "let a person set XDG_STATE_HOME to a directory with a shorter path and move mxv's own directory there, because the command, and every other one, looks for the records of the workspaces there",
            Then::Terminal(Call::new(words)),
        )
        .into(),
        ProxyError::LoadFailed { .. } => {
            fixed("fix what this error names, such as a route in the workspace's mxv.toml").into()
        }
        ProxyError::StartFailed { .. } | ProxyError::Store(_) | _ => Steps::from(fixed(
            "fix the cause that this error names, or that the log which this error names holds",
        ))
        .or(Recovery::Run(Call::new(&["proxy", "status"]))),
    }
}
