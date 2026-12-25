//! Why Caddy did not start, with the file that holds its output.

use phase::{StartProblem, WorkspaceId};

use super::Proxy;
use super::running::WORKSPACE;
use crate::printable::path_in_quotes;

impl Proxy {
    /// Returns why Caddy did not start, which `problem` says. No `mxv logs`
    /// shows Caddy's output, so a Caddy that exited is described with the
    /// file that holds it.
    pub(super) fn why_ended(&self, problem: &StartProblem) -> String {
        let StartProblem::Exited { code, signal, .. } = problem else {
            return problem.to_string();
        };
        let ended = match (code, signal) {
            (_, Some(signal)) => format!("signal {signal} ended it"),
            (Some(code), None) => format!("it exited with status {code}"),
            (None, None) => "it exited with a status that mxv could not read".to_owned(),
        };
        let log = WorkspaceId::try_from(WORKSPACE.to_owned())
            .ok()
            .and_then(|id| self.phase.status(&id, None).ok())
            .and_then(|status| status.rows.into_iter().find_map(|row| row.log));
        match log {
            Some(log) => format!("{ended}; its log is {}", path_in_quotes(&log)),
            None => ended,
        }
    }
}
