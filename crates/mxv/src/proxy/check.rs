//! `mxv proxy check`, which reads the state of the proxy and of the machine
//! around it and changes nothing.

use std::process::ExitCode;

use crumbkit::{Children, Listing, Row, Run};
use multiverse::Store;
use schemars::JsonSchema;
use serde::Serialize;

use super::{CHECK, ProxyFailure, fail};
use crate::environment::Environment;

/// One row of `mxv proxy check`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CheckLine {
    /// What the row checks.
    check: String,
    /// `ok`, `missing` for something that `mxv proxy install` or the person
    /// sets up, `failed` for something that is wrong, or `unknown` when mxv
    /// cannot tell.
    state: CheckOutcome,
    /// What mxv found.
    detail: String,
    /// The lines under the row, such as the line to add to `/etc/hosts`.
    notes: Vec<String>,
}

/// How a check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CheckOutcome {
    /// The check passed.
    Ok,
    /// Something is not set up yet.
    Missing,
    /// Something is wrong.
    Failed,
    /// mxv cannot tell. This row does not make the check fail.
    Unknown,
}

impl CheckLine {
    /// Returns the notes that follow the row.
    fn child_lines(&self) -> Vec<String> {
        self.notes.clone()
    }
}

impl Row for CheckLine {
    const COLUMNS: &'static [&'static str] = &["check", "state", "detail"];
    const CHILDREN: Option<Children<Self>> = Some(
        Children::field("notes")
            .lines(Self::child_lines)
            .help("one indented line under a row, such as the line to add to /etc/hosts for an extra host name that does not resolve to this machine."),
    );
    // A person copies the line and the address into the next step.
    const UNCUT_COLUMNS: &'static [&'static str] = &["detail"];
}

/// Reads the state of the proxy and of the machine around it. The check
/// never starts Caddy, loads a configuration, takes the proxy's lock or
/// trusts the authority.
pub(crate) fn check(environment: &Environment) -> Result<(Vec<CheckLine>, usize), crumbkit::Error> {
    let proxy = environment.proxy()?;
    let store = Store::new(environment.records()?);
    let result = proxy
        .check(&store, &*environment.resolver())
        .map_err(fail)?;
    let failing = result.failing();
    let lines = result
        .rows
        .into_iter()
        .map(|row| CheckLine {
            check: row.name.to_owned(),
            state: match row.state {
                multiverse::ProxyCheckState::Ok => CheckOutcome::Ok,
                multiverse::ProxyCheckState::Missing => CheckOutcome::Missing,
                multiverse::ProxyCheckState::Unknown => CheckOutcome::Unknown,
                multiverse::ProxyCheckState::Failed => CheckOutcome::Failed,
            },
            detail: row.detail,
            notes: row.notes,
        })
        .collect();
    Ok((lines, failing))
}

/// Prints the rows of the check, and then the failure that counts the rows
/// that are missing or failed, so a person sees both. The exit code is the
/// failure's.
pub(super) fn finish_check(output: Run, environment: &Environment) -> ExitCode {
    let (lines, failing) = match check(environment) {
        Ok(found) => found,
        Err(error) => return crumbkit::finish(output, CHECK, Err::<Listing<CheckLine>, _>(error)),
    };
    let total = lines.len();
    if failing == 0 {
        return crumbkit::finish(
            output,
            CHECK,
            Ok::<_, crumbkit::Error>(Listing::from_all(lines, None)),
        );
    }
    let mut sink = crumbkit::Sink::standard();
    let mut run = output.clone();
    let _ = crumbkit::finish_to(
        &mut sink,
        output,
        CHECK,
        Ok::<_, crumbkit::Error>(Listing::from_all(lines, None)),
    );
    run.fail(&mut sink, &ProxyFailure::CheckFailed { failing, total })
}
