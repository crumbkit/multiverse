//! `mxv pin` and `mxv unpin`, which say whether `mxv reclaim` may stop a
//! workspace.

use std::fmt;

use clap::Args;
use crumbkit::{Document, Prose};
use schemars::JsonSchema;
use serde::Serialize;

use crate::environment::Environment;
use crate::processes;

/// The document that `mxv pin` prints.
pub(crate) const PIN: Document<Prose<PinResult>> = Document::new(
    "mxv",
    "pin",
    1,
    "The workspace and whether it is pinned, which it is after the run.",
);

/// The document that `mxv unpin` prints.
pub(crate) const UNPIN: Document<Prose<PinResult>> = Document::new(
    "mxv",
    "unpin",
    1,
    "The workspace and whether it is pinned, which it is not after the run.",
);

/// The arguments of `mxv pin` and `mxv unpin`.
#[derive(Debug, Args)]
pub(crate) struct PinArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,
}

/// A workspace and whether it is pinned, as `mxv pin` and `mxv unpin`
/// print it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PinResult {
    /// The workspace's name.
    name: String,
    /// Whether `mxv reclaim` is kept from stopping the workspace.
    pinned: bool,
}

/// Prints whether reclaim may stop the workspace.
impl fmt::Display for PinResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.pinned {
            write!(
                formatter,
                "The workspace {} is pinned, so mxv reclaim never stops it.",
                self.name
            )
        } else {
            write!(
                formatter,
                "The workspace {} is not pinned, so mxv reclaim may stop it while it is idle.",
                self.name
            )
        }
    }
}

/// Pins or unpins, as `pinned` says, the workspace that `args` names, or
/// else the one that holds the current directory.
pub(crate) fn pin(
    environment: &Environment,
    args: &PinArgs,
    pinned: bool,
) -> Result<Prose<PinResult>, crumbkit::Error> {
    let workspace = processes::set_pinned(environment, args.workspace.as_ref(), pinned)?;
    Ok(Prose::new(PinResult {
        name: workspace.name.to_string(),
        pinned: workspace.pinned,
    }))
}
