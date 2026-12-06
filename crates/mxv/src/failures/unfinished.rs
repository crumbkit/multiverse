//! The failure of a removal that deleted the workspace's record and then
//! could not delete the rest.

use std::fmt;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery};
use multiverse::{Error, Leftovers, RemovalStep, UnfinishedRemoval};

use super::shown;

#[cfg(test)]
mod tests;

/// The code of a removal that deleted the workspace's record and checkouts
/// and then failed, so what its message names remains.
pub(crate) const REMOVE_UNFINISHED: Code = Code::from_spelling("mxv::remove::unfinished");

/// A removal that deleted the workspace's record and checkouts and then
/// failed. `mxv remove` finds no record of the name any more, so only
/// `mxv repair --orphans` deletes what remains.
#[derive(Debug)]
pub(crate) struct RemoveUnfinished {
    /// The workspace's name.
    name: String,
    /// The step that failed.
    step: RemovalStep,
    /// What the failed step and the steps after it left.
    left: Leftovers,
    /// Why the step failed.
    error: Error,
}

impl From<UnfinishedRemoval> for RemoveUnfinished {
    fn from(unfinished: UnfinishedRemoval) -> Self {
        Self {
            name: unfinished.removal.workspace.name.to_string(),
            step: unfinished.step,
            left: unfinished.left,
            error: unfinished.error,
        }
    }
}

impl RemoveUnfinished {
    /// Returns what the failed step deletes, as the message names it.
    const fn target(&self) -> &'static str {
        match self.step {
            RemovalStep::RunFiles => "run files",
            RemovalStep::Volumes => "docker volumes",
            RemovalStep::ServiceData => "service data",
        }
    }

    /// Returns the words that name each thing that remains, without `its`,
    /// in the order of the removal's steps.
    fn remaining(&self) -> Vec<String> {
        let mut words = Vec::new();
        if self.left.run_files.is_some() {
            words.push("run files".to_owned());
        }
        if !self.left.volumes.is_empty() {
            words.push("docker volumes".to_owned());
        }
        if let Some(dir) = &self.left.services {
            words.push(format!(
                "service data at {}, which holds the PostgreSQL cluster and its secret,",
                shown(dir)
            ));
        }
        words
    }
}

impl fmt::Display for RemoveUnfinished {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cause = self.error.to_string();
        let stop = if cause.ends_with(['.', '?', '!']) {
            ""
        } else {
            "."
        };
        write!(
            formatter,
            "mxv removed the workspace {}'s record and checkouts, then could not delete its {}: {cause}{stop}",
            self.name,
            self.target()
        )?;
        let words = self.remaining();
        let Some((last, rest)) = words.split_last() else {
            return Ok(());
        };
        let list = if rest.is_empty() {
            last.clone()
        } else {
            format!("{} and its {last}", rest.join(", its "))
        };
        // Service data alone is the one item that takes a singular verb.
        let remain = if rest.is_empty() && self.left.services.is_some() {
            "remains"
        } else {
            "remain"
        };
        write!(
            formatter,
            " Its {list} {remain} until a repair lists what no record names and deletes it after you confirm"
        )
    }
}

impl std::error::Error for RemoveUnfinished {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        // The message holds the error's own text.
        self.error.source()
    }
}

impl Failure for RemoveUnfinished {
    fn code(&self) -> Code<'_> {
        REMOVE_UNFINISHED
    }

    fn recovery(&self) -> Recovery {
        let sweep = Call::new(&["repair"]).flag("orphans");
        // `mxv repair --orphans` keeps docker volumes without the flag.
        Recovery::Run(if self.left.volumes.is_empty() {
            sweep
        } else {
            sweep.flag("delete_volumes")
        })
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![
            Field::new("name", &self.name),
            Field::new("run_files", self.left.run_files.as_deref().map(shown)),
            Field::new("volumes", FieldValue::list(&self.left.volumes)),
            Field::new("services", self.left.services.as_deref().map(shown)),
        ]
    }
}
