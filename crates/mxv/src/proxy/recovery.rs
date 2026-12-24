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
use crate::failures::steps::{Steps, retry_after};
use crate::question::seen;

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &ProxyFailure) -> Steps {
    match failure {
        ProxyFailure::Library(error) => library_steps(error),
        ProxyFailure::NotRunning => Steps::from(Recovery::Run(start())).or(asks(&["proxy", "trust"])),
        ProxyFailure::TrustNeedsPerson(words) | ProxyFailure::ForwardNeedsPerson(words) => {
            asks(words).into()
        }
        ProxyFailure::CheckFailed { .. } => Steps::from(retry_after(
            "fix each row that is marked missing or failed as its line says, and let a person do what needs a password, such as a line in /etc/hosts",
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

/// Returns `mxv proxy start`.
fn start() -> Call {
    Call::new(&["proxy", "start"])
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

/// Returns the step for a person who makes `repair`, which changes this
/// machine or where the proxy listens, and then starts the proxy.
fn changed(repair: String) -> Recovery {
    Recovery::after(
        format!(
            "let a person {repair}, because the command then starts the one proxy that serves every workspace of this machine"
        ),
        Then::Terminal(start()),
    )
}

/// Returns the next steps of `error`, which kept the proxy from running.
fn library_steps(error: &ProxyError) -> Steps {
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
            Then::Terminal(start()),
        )
        .into(),
        ProxyError::LoadFailed { .. } => Recovery::after(
            "fix what this error names, such as a route in the workspace's mxv.toml",
            Then::Run(start()),
        )
        .into(),
        ProxyError::StartFailed { .. } | ProxyError::Store(_) | _ => Steps::from(Recovery::after(
            "fix the cause that this error names",
            Then::Run(start()),
        ))
        .or(Recovery::Run(Call::new(&["proxy", "status"]))),
    }
}
