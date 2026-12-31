//! What `mxv up` and `mxv restart` print once their units started.

use multiverse::{ProcessStatus, SecretFailure};

use crate::endpoints::addresses;
use crate::environment::Environment;
use crate::processes::ending::end;
use crate::processes::started::{not_started, started};
use crate::processes::{Context, StartedRows};
use crate::proxy::Served;
use crate::rows::{ProcessRow, UnitRow};

/// What a start leaves to print, and the units that it left out.
#[derive(Debug)]
pub(in crate::processes) struct Rows {
    /// The words of the command whose document holds the rows.
    command: &'static [&'static str],
    /// The units of the rows.
    statuses: Vec<ProcessStatus>,
    /// The units that lack a secret, each a failure of the document.
    withheld: Vec<SecretFailure>,
    /// Each unit that lacks a secret, or that depends on one that does.
    left_out: Vec<String>,
}

impl Rows {
    /// Returns the rows of `statuses` and the failures of `withheld` for the
    /// command `command`.
    pub(super) fn new(
        command: &'static [&'static str],
        statuses: Vec<ProcessStatus>,
        withheld: Vec<SecretFailure>,
    ) -> Self {
        let lacking = withheld.iter().map(|failure| failure.consumer.to_string());
        let blocked = statuses.iter().filter(|status| not_started(status));
        let left_out = lacking
            .chain(blocked.map(|status| status.name.clone()))
            .collect();
        Self {
            command,
            statuses,
            withheld,
            left_out,
        }
    }

    /// Returns the rows of a command whose every named unit is refused, and
    /// says on standard error that nothing builds or starts. `reclaimed` says
    /// that the command named none, and its units are those that `mxv reclaim`
    /// stopped.
    pub(super) fn refused(
        command: &'static [&'static str],
        context: &Context,
        (statuses, withheld): (Vec<ProcessStatus>, Vec<SecretFailure>),
        reclaimed: bool,
    ) -> Self {
        crate::notice(if reclaimed {
            "every unit that `mxv reclaim` stopped is refused, so mxv builds and starts nothing"
        } else if context.restart {
            "every unit that the command names is refused, so mxv builds, stops and starts nothing"
        } else {
            "every unit that the command names is refused, so mxv builds and starts nothing"
        });
        Self::new(command, statuses, withheld)
    }

    /// Leaves the last line of the command in `served` when a unit was left
    /// out, and returns the rows that the command prints. The default text
    /// gives each unit's address, so `served` no longer names a URL that a row
    /// holds.
    pub(super) fn ended(
        self,
        environment: &Environment,
        context: &Context,
        served: &mut Served,
    ) -> StartedRows {
        end(context, &self.left_out, served);
        let Self {
            command,
            statuses,
            withheld,
            ..
        } = self;
        if !context.text {
            let row = |status: &ProcessStatus| ProcessRow::from(status);
            return StartedRows::Document(started(command, context, &statuses, withheld, row));
        }
        let addresses = addresses(environment, &context.store, &context.workspace, &statuses);
        served.leave_out(&addresses.routes);
        let row = |status: &ProcessStatus| {
            UnitRow::new(&ProcessRow::from(status), addresses.of(&status.name))
        };
        StartedRows::Text(started(command, context, &statuses, withheld, row))
    }
}
