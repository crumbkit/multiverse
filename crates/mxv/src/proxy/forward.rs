//! `mxv proxy forward install` and `mxv proxy forward remove`, which give
//! the routes' browser names no port on a Mac, and take that away again.
//!
//! Each runs the helper `mxv-forward`, which ships beside `mxv`, as root
//! through `/usr/bin/sudo`, without a shell, at the person's terminal so
//! sudo can ask for the password. It then brings Caddy in line, which
//! moves the routes onto Caddy's sockets after an install and back onto
//! its ports after a removal.

use std::fmt;
use std::path::{Path, PathBuf};

use crumbkit::{Call, Document, Prose, Run};
use multiverse::forward::Forwarder;
use multiverse::{ForwardVerb, Proxy, Store, SyncMode};
use schemars::JsonSchema;
use serde::Serialize;

use super::{ProxyFailure, fail};
use crate::calls;
use crate::environment::Environment;

#[cfg(test)]
mod tests;

/// The program that runs the helper as root.
const SUDO: &str = "/usr/bin/sudo";

/// The document that `mxv proxy forward install` prints.
pub(crate) const FORWARD_INSTALL: Document<Prose<ForwardResult>> = Document::new(
    "mxv",
    "proxy-forward-install",
    1,
    "The state of the forwarder once the install is done, and whether the routes' URLs now carry no port.",
);

/// The document that `mxv proxy forward remove` prints.
pub(crate) const FORWARD_REMOVE: Document<Prose<ForwardResult>> = Document::new(
    "mxv",
    "proxy-forward-remove",
    1,
    "The state of the forwarder once the removal is done.",
);

/// What `mxv proxy forward install` or `remove` left.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ForwardResult {
    /// `install` or `remove`.
    command: &'static str,
    /// What launchd reports about the forwarder afterwards: `absent`,
    /// `switched-off`, `part-installed`, `other-socket` or `serving`.
    forwarder: &'static str,
}

impl fmt::Display for ForwardResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.command, self.forwarder) {
            ("install", "serving") => formatter.write_str(
                "mxv's forwarder serves ports 80 and 443. Each route's URL now has no port, such as https://<route>.<workspace>.mxv.localhost.",
            ),
            ("install", state) => write!(
                formatter,
                "mxv-forward install finished, and launchd reports the forwarder as {state}; {} says what is missing.",
                check()
            ),
            (_, "absent") => formatter.write_str(
                "mxv removed the forwarder. Each route's URL carries the HTTPS port again.",
            ),
            (_, state) => write!(
                formatter,
                "mxv-forward uninstall finished, and launchd still reports the forwarder as {state}; {} says what is left.",
                check()
            ),
        }
    }
}

/// Returns the command that says what the forwarder lacks or left.
fn check() -> String {
    calls::ticked(&Call::new(&["proxy", "check"]))
}

/// Returns the word that the result gives for `state`.
const fn state_word(state: &Forwarder) -> &'static str {
    match state {
        Forwarder::Absent => "absent",
        Forwarder::SwitchedOff => "switched-off",
        Forwarder::PartInstalled { .. } => "part-installed",
        Forwarder::OtherSocket { .. } => "other-socket",
        Forwarder::Loaded => "serving",
    }
}

/// How the helper ended: done, or how it failed, in a phrase.
type Ended = Result<(), String>;

/// The steps of `mxv proxy forward` that touch the machine, so that a test
/// can stand in for each one.
pub(crate) struct ForwardSteps<'a> {
    /// Whether a person at a terminal can type the password.
    pub(crate) can_answer: bool,
    /// Whether this system is macOS, the only one with the forwarder.
    pub(crate) macos: bool,
    /// The helper beside `mxv`, when it is there.
    pub(crate) helper: Option<PathBuf>,
    /// Explains and runs the helper with sudo, and says whether it
    /// succeeded, or how it ended.
    pub(crate) run: &'a mut dyn FnMut(&Path) -> Result<Ended, crumbkit::Error>,
    /// Brings Caddy in line and returns the forwarder's state.
    pub(crate) after: &'a mut dyn FnMut() -> Result<Forwarder, crumbkit::Error>,
}

/// Runs the steps of `mxv proxy forward <verb>` in order, and refuses
/// before sudo runs when nobody can type the password, when the system is
/// not macOS, or when the helper is missing. A helper that fails leaves
/// Caddy as it was.
pub(crate) fn forward_with(
    verb: ForwardVerb,
    steps: ForwardSteps<'_>,
) -> Result<ForwardResult, crumbkit::Error> {
    let words: &'static [&'static str] = match verb {
        ForwardVerb::Install => &["proxy", "forward", "install"],
        ForwardVerb::Uninstall => &["proxy", "forward", "remove"],
    };
    if !steps.macos {
        return Err(ProxyFailure::ForwardUnsupported.into());
    }
    if !steps.can_answer {
        return Err(ProxyFailure::ForwardNeedsPerson(words).into());
    }
    let helper = steps
        .helper
        .ok_or(ProxyFailure::ForwardHelperMissing(words))?;
    if let Err(ended) = (steps.run)(&helper)? {
        return Err(ProxyFailure::ForwardFailed { ended, words }.into());
    }
    let state = (steps.after)()?;
    Ok(ForwardResult {
        command: match verb {
            ForwardVerb::Install => "install",
            ForwardVerb::Uninstall => "remove",
        },
        forwarder: state_word(&state),
    })
}

/// Returns the lines that say what the helper will do as root, before sudo
/// asks for the password.
fn explanation(verb: ForwardVerb, dir: &Path) -> Vec<String> {
    match verb {
        ForwardVerb::Install => vec![
            "mxv will run mxv-forward install as root with sudo, which asks for your password.".to_owned(),
            "As root, mxv-forward copies itself to /Library/Application Support/mxv/forward and installs four launchd jobs that listen on 127.0.0.1 and ::1 at ports 80 and 443.".to_owned(),
            format!(
                "Each job passes its connections, running as you, to Caddy's sockets in {}. macOS then shows a notice that a background item was added.",
                crate::question::seen(dir)
            ),
        ],
        ForwardVerb::Uninstall => vec![
            "mxv will run mxv-forward uninstall as root with sudo, which asks for your password, to remove the four launchd jobs and the copy in /Library/Application Support/mxv/forward.".to_owned(),
        ],
    }
}

/// Runs `mxv proxy forward install` or `remove`.
pub(crate) fn forward(
    output: &Run,
    environment: &Environment,
    verb: ForwardVerb,
) -> Result<Prose<ForwardResult>, crumbkit::Error> {
    let proxy = environment.proxy()?;
    let helper = environment.forward_helper().filter(|path| path.is_file());
    let mut run = |helper: &Path| -> Result<Ended, crumbkit::Error> {
        if verb == ForwardVerb::Install {
            proxy.make_dir().map_err(fail)?;
        }
        crate::say(&explanation(verb, &proxy.settings().dir()));
        let words = proxy.forward_words(Path::new(SUDO), helper, verb);
        Ok(match Proxy::run_at_terminal(&words) {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(status.to_string()),
            Err(error) => Err(error.to_string()),
        })
    };
    let mut after = || -> Result<Forwarder, crumbkit::Error> {
        match verb {
            ForwardVerb::Install => proxy.ensure_token().map_err(fail)?,
            ForwardVerb::Uninstall => proxy.remove_token().map_err(fail)?,
        }
        let store = Store::new(environment.records()?);
        proxy.sync(&store, SyncMode::Start, false).map_err(fail)?;
        Ok(proxy.forwarder())
    };
    let result = forward_with(
        verb,
        ForwardSteps {
            can_answer: !output.no_input() && crate::person_can_answer(),
            macos: cfg!(target_os = "macos"),
            helper,
            run: &mut run,
            after: &mut after,
        },
    )?;
    Ok(Prose::new(result))
}
