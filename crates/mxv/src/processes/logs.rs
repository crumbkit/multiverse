//! The verb `logs`, which prints the log of one unit of a workspace, also
//! while the workspace's manifest does not load.

use std::io::{self, Write as _};
use std::ops::ControlFlow;
use std::process::ExitCode;

use crumbkit::Run;
use multiverse::phase::{Cancel, LogNote};

use super::manifest::manifest_or_error;
use super::{LOGS, TOUCH_EVERY, context};
use crate::cli::LogsArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::grants::printable;
use crate::rows::LogLine;
use crate::run_failures::RunFailure;
use crate::signals::{Cancelling, Kind};

/// Maximum bytes of existing log lines printed at startup (half with `--follow`).
const LOG_BUDGET: usize = 1 << 20;

/// Prints the last lines of the log of the process that `args` names, and
/// with `--follow` each later line until the reader stops. When the manifest
/// does not load, it finds the process in phase's run record and warns, or
/// fails with the manifest's error when the record does not hold it.
pub(crate) fn logs(output: Run, environment: &Environment, args: &LogsArgs) -> ExitCode {
    let json = output.is_json();
    let document = json.then(document_bytes);
    let context = match context(environment, args.workspace.as_ref(), &[]) {
        Ok(context) => context,
        Err(error) => return crumbkit::finish(output, LOGS, Err(error)),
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
    let room = LOG_BUDGET / if args.follow { 2 } else { 1 };
    let mut written: u64 = 0;
    let mut pass = |line: String| match write_stdout_line(&LogLine::new(line), json) {
        Ok(bytes) => {
            written = written.saturating_add(bytes);
            ControlFlow::Continue(())
        }
        Err(_) => ControlFlow::Break(()),
    };
    // phase gives each note at most once for a read, and says in it why
    // the log passed no lines, or fewer than asked for.
    let mut noted = |note: LogNote| {
        let said = if note == LogNote::Shortened {
            format!(
                "the last lines asked for do not fit in the {room} bytes that mxv prints of them, so it prints only the newest"
            )
        } else {
            note.to_string()
        };
        crate::warn(&[format!("`{}`: {said}", args.process)]);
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
            room,
            cost: &|text| printed_bytes(text, document),
        },
    );
    // A signal that stopped the read ends mxv here, before anything more is
    // printed.
    reading.end();
    match found {
        Ok(true) => crumbkit::events::ended(0, Some(written)),
        // The manifest that does not load may declare the unit, so its
        // error is the one to fix.
        Ok(false) => crumbkit::finish(
            output,
            LOGS,
            Err(crumbkit::Error::from(manifest_error.unwrap_or_else(|| {
                RunFailure::UnknownProcess {
                    workspace: context.workspace.name.to_string(),
                    process: args.process.clone(),
                }
            }))),
        ),
        Err(error) => crumbkit::finish(output, LOGS, Err(MxvFailure::from(error))),
    }
}

/// Formats one log line as plain escaped text or a single-line JSON document.
fn format_line(item: &LogLine, json: bool) -> String {
    if json {
        use std::fmt::Write as _;
        let mut out = format!("{{\"schema\":\"{LOGS}\",\"data\":{{\"line\":\"");
        for ch in item.line().chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\x08' => out.push_str("\\b"),
                '\x0c' => out.push_str("\\f"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push_str("\"}}\n");
        out
    } else {
        format!("{}\n", crumbkit::escaped(item.line()))
    }
}

/// Writes one log line directly to standard output and flushes it.
#[expect(
    clippy::disallowed_methods,
    reason = "mxv logs streams lines directly to stdout as they arrive"
)]
fn write_stdout_line(item: &LogLine, json: bool) -> io::Result<u64> {
    let line = format_line(item, json);
    let mut stdout = io::stdout().lock();
    stdout.write_all(line.as_bytes())?;
    stdout.flush()?;
    Ok(u64::try_from(line.len()).unwrap_or(u64::MAX))
}

/// Returns how many bytes a line's JSON document takes besides what stands
/// for the line's text.
fn document_bytes() -> usize {
    format!("{{\"schema\":\"{LOGS}\",\"data\":{{\"line\":\"\"}}}}\n").len()
}

/// Returns how many bytes `text` takes when it is printed as a line of the
/// log, in a JSON document of `document` other bytes when that is given.
fn printed_bytes(text: &str, document: Option<usize>) -> usize {
    document.map_or_else(
        || crumbkit::escaped(text).len() + 1,
        |document| document + text.bytes().map(json_bytes).sum::<usize>(),
    )
}

/// Returns how many bytes `byte` takes in a JSON string, which has short
/// escapes for seven characters and a `\u` escape for each other one below
/// U+0020, and holds every other character as it is.
const fn json_bytes(byte: u8) -> usize {
    match byte {
        b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
        0x00..=0x1f => 6,
        _ => 1,
    }
}

#[cfg(test)]
mod tests;
