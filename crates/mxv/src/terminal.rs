//! What mxv asks, warns and reads at the person's terminal, beside the
//! result that crumbkit prints, and whether a person can answer there.
//!
//! This module owns mxv's standard streams for these uses (BASE-5).

use crate::question::heard::Heard;
use crate::question::{self, Question};

/// Reports whether mxv's standard input is a terminal, which `mxv exec`
/// passes to phase so a container's command gets a terminal of its own.
pub(crate) fn stdin_is_terminal() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard input, and `mxv exec` asks only whether it is a terminal"
    )]
    let stdin = std::io::stdin();
    stdin.is_terminal()
}

/// Reports whether mxv's standard output is a terminal, which `mxv exec`
/// checks with standard input before it gives a container's command a
/// terminal.
pub(crate) fn stdout_is_terminal() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard output, and `mxv exec` asks only whether it is a terminal"
    )]
    let stdout = std::io::stdout();
    stdout.is_terminal()
}

/// Reports whether a person can answer a question: mxv's standard input
/// and standard error are both terminals, and crumbkit detects no coding
/// agent. It asks crumbkit about an agent only when both are terminals.
/// `mxv up`, `restart`, `grant`, `preflight` and `proxy install` and
/// `trust` ask only then.
pub(crate) fn person_can_answer() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and `mxv up` asks only whether it is a terminal"
    )]
    let stderr = std::io::stderr();
    stdin_is_terminal() && stderr.is_terminal() && crumbkit::agent::detect().is_none()
}

/// Returns the size of the terminal that a question prints at, which is mxv's
/// standard error.
pub(crate) fn screen() -> question::ending::Screen {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and a question asks only how large it is"
    )]
    let stderr = std::io::stderr();
    let size = rustix::termios::tcgetwinsize(&stderr).ok();
    question::ending::Screen::of(size.map(|size| (size.ws_col, size.ws_row)))
}

/// Asks `question` on standard error and reads the answer from standard
/// input, as [`answered`] does. Call it only when [`person_can_answer`] is
/// true and `output` has no `--no-input`.
pub(crate) fn ask(output: &mut crumbkit::Run, question: impl Into<Question>) -> bool {
    answered(
        output,
        &mut stderr_writer(),
        &mut stdin_reader(),
        &question.into(),
    )
}

/// Asks `question` on `stderr`, reads one line from `input` and reports whether
/// it was `y` or `yes`, as [`ask_to`] does. A `d` prints the details of the
/// question, when it has some, and asks it again. Every other answer is no.
pub(crate) fn answered(
    output: &mut crumbkit::Run,
    stderr: &mut impl std::io::Write,
    input: &mut impl std::io::BufRead,
    question: &Question,
) -> bool {
    let mut text = &question.text;
    loop {
        let mut heard = Heard::new(&mut *input);
        let mut sink = crumbkit::Sink::with_input(std::io::sink(), &mut *stderr, &mut heard, true);
        if ask_to(output, &mut sink, text) {
            return true;
        }
        match &question.detailed {
            Some(detailed) if heard.asks_for_details() => text = detailed,
            _ => return false,
        }
    }
}

/// Asks `question` through `sink` with crumbkit's `Run::confirm_lines_to`,
/// which adds ` [y/N] ` and reads one line, and reports whether the answer was
/// `y` or `yes`. Every failure of the question is no, and so is a dry run,
/// which reads no input.
fn ask_to<O, E, I>(
    output: &mut crumbkit::Run,
    sink: &mut crumbkit::Sink<O, E, I>,
    question: &str,
) -> bool
where
    O: std::io::Write,
    E: std::io::Write,
    I: std::io::BufRead,
{
    let question = question::lines(question);
    #[expect(
        clippy::disallowed_methods,
        reason = "ask_to asks the questions that no flag answers, and escapes each"
    )]
    let mut answer = |output: &mut crumbkit::Run| {
        output.confirm_lines_to(sink, crumbkit::Yes::default(), question.clone())
    };
    !output.is_dry_run() && answer(output).is_ok()
}

/// Returns a reader of mxv's standard input, where a person answers the
/// question of `mxv up` about wider permissions.
pub(crate) fn stdin_reader() -> std::io::StdinLock<'static> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard input, where a person answers the question of `mxv up`"
    )]
    let stdin = std::io::stdin();
    stdin.lock()
}

/// Returns a writer to mxv's standard error, which receives a build's
/// output from the pipe that the build writes to.
pub(crate) fn stderr_writer() -> Box<dyn std::io::Write + Send> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and a build's output goes there beside the command's result"
    )]
    let stderr = std::io::stderr();
    Box::new(stderr)
}

/// Prints `line` on standard error: what deadband wrote about a wait for a
/// place, or what mxv does about a task's services before it runs the task.
pub(crate) fn notice(line: &str) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and this line goes there beside the command's result"
    )]
    let mut stderr = std::io::stderr();
    // A line that cannot be written changes nothing the command does, so
    // its failure is ignored.
    drop(writeln!(stderr, "mxv: {line}."));
}

/// Prints each of `lines` on standard error as it is, for a command whose
/// notes carry their own words and punctuation.
pub(crate) fn say(lines: &[String]) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and a lifecycle verb says what the proxy serves there beside its result"
    )]
    let mut stderr = std::io::stderr();
    for line in lines {
        // A line that cannot be written changes nothing the command does,
        // so its failure is ignored.
        drop(writeln!(stderr, "{line}"));
    }
}

/// Prints each of `warnings` on standard error as a line of its own, for
/// a command such as `mxv up` whose result has no field for them.
pub(crate) fn warn(warnings: &[String]) {
    use std::io::Write as _;
    if warnings.is_empty() {
        return;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and a warning goes there beside the command's result"
    )]
    let mut stderr = std::io::stderr();
    for warning in warnings {
        // A warning that cannot be written changes nothing the command
        // does, so its failure is ignored. A warning names files and
        // branches that a repository chose, so it prints escaped.
        drop(writeln!(stderr, "{}", warning_line(warning)));
    }
}

/// Returns the line of standard error that prints `warning`, with each
/// control and format character of it escaped.
pub(super) fn warning_line(warning: &str) -> String {
    format!("warning: {}.", multiverse::printable(warning))
}

/// Prints `line` on standard error, dim where the terminal and the colour
/// variables allow styles, as what the command does at the moment. Call it only
/// when crumbkit's `Output::progress_allowed` is true, so a pipe, a file and
/// `--json` receive no progress line.
pub(crate) fn progress(line: &str) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and this progress line is drawn only when crumbkit allows progress"
    )]
    let stderr = std::io::stderr();
    let dim = clap::builder::styling::Style::new().dimmed();
    // A progress line that cannot be written changes nothing the command
    // does, so its failure is ignored.
    drop(writeln!(
        anstream::AutoStream::auto(stderr),
        "{dim}{line}{dim:#}"
    ));
}

/// Tells the person at a terminal that `mxv new` waits up to `wait` for
/// another mxv command to release the lock of `mirror`. `mxv new` passes
/// it to the library only when crumbkit's `Output::progress_allowed` is
/// true, so a pipe, a file and `--json` receive no progress line.
pub(crate) fn mirror_wait_notice(mirror: &std::path::Path, wait: std::time::Duration) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/terminal.rs owns standard error, and this progress line is drawn only when crumbkit allows progress"
    )]
    let mut stderr = std::io::stderr();
    // A progress line that cannot be written changes nothing the command
    // does, so its failure is ignored.
    drop(writeln!(
        stderr,
        "mxv is waiting up to {} seconds for another mxv command to finish with the mirror {}.",
        wait.as_secs(),
        crate::question::seen(mirror)
    ));
}
