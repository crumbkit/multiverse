//! The verb `logs`, which prints the log of one unit of a workspace, also
//! while the workspace's manifest does not load.

use std::ops::ControlFlow;
use std::process::ExitCode;

use crumbkit::Run;
use multiverse::phase::Cancel;

use super::manifest::manifest_or_error;
use super::{LOGS, TOUCH_EVERY, context};
use crate::cli::LogsArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::grants::printable;
use crate::rows::LogLine;
use crate::run_failures::RunFailure;
use crate::signals::{Cancelling, Kind};

/// Prints the last lines of the log of the process that `args` names, and
/// with `--follow` each later line until the reader stops. When the manifest
/// does not load, it finds the process in phase's run record and warns, or
/// fails with the manifest's error when the record does not hold it.
///
/// phase runs a container's `docker logs` in a process group of its own,
/// which a Ctrl-C at the terminal does not reach, so the read is open work
/// of mxv's signal module: a signal stops `docker logs` and every process
/// that it started, and mxv then ends as the signal ends it.
pub(crate) fn logs(output: Run, environment: &Environment, args: &LogsArgs) -> ExitCode {
    let mut streaming = match crumbkit::stream(output, LOGS) {
        Ok(streaming) => streaming,
        Err(code) => return code,
    };
    let context = match context(environment, args.workspace.as_ref(), &[]) {
        Ok(context) => context,
        Err(error) => return streaming.end(Err(error)),
    };
    // A person who follows a log is using the workspace, so mxv touches it
    // while it follows.
    let _toucher = args.follow.then(|| {
        context
            .runs
            .keep_touched(&context.workspace.name, TOUCH_EVERY)
    });
    let (manifest, manifest_error) = manifest_or_error(&context.workspace);
    let manifest_error = manifest_error.map(RunFailure::manifest_of(&context.workspace));
    // A unit that the run record does not hold fails with this error below,
    // so the warning would only say it twice.
    let absent = || {
        context
            .runs
            .status(&context.workspace, None)
            .is_ok_and(|units| units.iter().all(|unit| unit.name != args.process))
    };
    if let Some(error) = manifest_error.as_ref().filter(|_| !absent()) {
        crate::warn(&[format!(
            "the manifest cannot be used, so the units come from the run records: {}",
            printable(&error.to_string())
        )]);
    }
    let mut pass = |line: String| {
        if streaming.item(&LogLine::new(line)).is_break() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    // phase gives each note at most once for a read, and says in it why
    // the log passed no lines.
    let mut noted = |note: multiverse::phase::LogNote| {
        crate::warn(&[format!("`{}`: {note}", args.process)]);
    };
    let cancel = Cancel::new();
    let reading = Cancelling::open(Kind::Follow, &cancel);
    let found = context.runs.logs(
        &context.workspace,
        manifest.as_ref(),
        &args.process,
        (args.lines, args.follow),
        &cancel,
        &mut multiverse::LogOutput {
            pass: &mut pass,
            noted: &mut noted,
        },
    );
    // A signal that stopped the read ends mxv here, before anything more is
    // printed.
    reading.end();
    match found {
        Ok(true) => streaming.end(Ok::<(), crumbkit::Error>(())),
        // The manifest that does not load may declare the unit, so its
        // error is the one to fix.
        Ok(false) => streaming.end(Err(crumbkit::Error::from(manifest_error.unwrap_or_else(
            || RunFailure::UnknownProcess {
                workspace: context.workspace.name.to_string(),
                process: args.process.clone(),
            },
        )))),
        Err(error) => streaming.end(Err(MxvFailure::from(error))),
    }
}
