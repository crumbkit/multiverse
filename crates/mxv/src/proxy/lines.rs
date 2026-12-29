//! The warnings about the proxy that a lifecycle verb prints on standard
//! error after its result, which has no place for a next step, so each line
//! names its command.

use crumbkit::{Call, Failure, Spelling};
use multiverse::{ProxyError, SyncMode, WorkspaceName};

use super::{code_of, recovery};
use crate::caller::{CONTAINER_GOES, FORWARD_ALLOWS};
use crate::calls;
use crate::failures::MxvFailure;

/// Returns the warning that the installed forwarder relay is out of date,
/// when a sync found it so.
pub(super) fn stale_line(synced: &multiverse::Synced) -> Option<String> {
    synced.forwarder_stale.then(|| {
        format!(
            "warning: the installed mxv-forward did not report the relay code of this mxv; to replace it, let a person at a terminal run {}, because {FORWARD_ALLOWS}.",
            calls::ticked(&Call::new(&["proxy", "forward", "install"]))
        )
    })
}

/// Returns the lines that tell the person which running workspaces keep the
/// old URL in their variables because `workspace` took a name from them.
/// `running` says whether a workspace has a unit that runs. Each line names
/// the command that gives the workspace its variables again, and what the
/// restart loses. mxv keeps no
/// memory of who held a name before, so a workspace that started while the
/// name was already shadowed gets the line too.
pub(super) fn displaced_lines(
    workspace: &WorkspaceName,
    displaced: &[WorkspaceName],
    running: &mut dyn FnMut(&WorkspaceName) -> bool,
) -> Vec<String> {
    displaced
        .iter()
        .filter(|other| running(other))
        .map(|other| {
            format!(
                "note: {workspace} now serves a name that {other} also declares, and {other} runs with the URL it was given when it started; {} gives it the current variables, and {CONTAINER_GOES}.",
                calls::ticked(&Call::new(&["restart"]).value("workspace", other.as_str()))
            )
        })
        .collect()
}

/// Returns the lines of the warning for a sync of the routes of `name` that
/// `error` stopped.
pub(super) fn warning(name: &WorkspaceName, mode: SyncMode, error: ProxyError) -> Vec<String> {
    let code = match &error {
        ProxyError::Store(_) => None,
        ProxyError::PortHeld { .. }
        | ProxyError::PortDenied { .. }
        | ProxyError::CaddyMissing { .. }
        | ProxyError::CaddyTooOld { .. }
        | ProxyError::StartFailed { .. }
        | ProxyError::LoadFailed { .. }
        | ProxyError::SocketPathTooLong { .. } => Some(Spelling::COLONS.spell(code_of(&error))),
        _ => Some(Spelling::COLONS.spell(code_of(&error))),
    };
    let what = match mode {
        SyncMode::Start => "serve",
        SyncMode::IfRunning => "update",
    };
    let repair = recovery::repair(&error);
    let reason = match error {
        ProxyError::Store(inner) => {
            let failure = MxvFailure::from(inner);
            let spelled = Spelling::COLONS.spell(Failure::code(&failure));
            return vec![
                format!("warning: mxv could not {what} the routes of {name}, because {failure}."),
                format!("{}error code: {spelled}", still_run(mode)),
            ];
        }
        ProxyError::PortHeld { .. }
        | ProxyError::PortDenied { .. }
        | ProxyError::CaddyMissing { .. }
        | ProxyError::CaddyTooOld { .. }
        | ProxyError::StartFailed { .. }
        | ProxyError::LoadFailed { .. }
        | ProxyError::SocketPathTooLong { .. } => error.to_string(),
        _ => error.to_string(),
    };
    vec![
        format!("warning: mxv could not {what} the routes of {name}, because {reason}."),
        format!(
            "{repair}. {}error code: {}",
            still_run(mode),
            code.unwrap_or_default()
        ),
    ]
}

/// Returns the sentence that says the units still run after a verb that
/// starts them, and nothing after a verb that stops or removes them.
fn still_run(mode: SyncMode) -> &'static str {
    match mode {
        SyncMode::Start => "The units still run. ",
        SyncMode::IfRunning => "",
    }
}

#[cfg(test)]
mod tests {
    use super::stale_line;

    #[test]
    fn only_a_relay_that_is_out_of_date_gives_the_warning_which_names_the_install() {
        let mut synced = multiverse::Synced::default();
        assert_eq!(stale_line(&synced), None);
        synced.forwarder_stale = true;
        assert_eq!(
            stale_line(&synced).as_deref(),
            Some(
                "warning: the installed mxv-forward did not report the relay code of this mxv; to replace it, let a person at a terminal run `mxv proxy forward install`, because the command asks that person for the password of sudo and installs mxv-forward as root, which passes ports 80 and 443 of this machine to mxv's proxy."
            )
        );
    }
}
