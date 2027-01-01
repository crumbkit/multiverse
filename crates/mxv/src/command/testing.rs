//! What the tests of each place that prints a command line share: the
//! values that a shell would split or expand, and the check that reads each
//! printed command line back through sh, bash, zsh and fish.

use clap::{CommandFactory as _, Parser as _};
use crumbkit::{Recovery, RenderCall as _, Then};

use crate::cli::{Cli, Verb};
use crate::failures::add::Given;

/// The values that each place puts into its command lines, each of which a
/// shell would split, expand or read as something else when unquoted.
pub(crate) const VALUES: [&str; 7] = ["Jane's notes", "a b", "=ls", "%self", "-n", "", "C:\\books"];

/// A text with a line feed and a text with a backtick, which no command
/// line prints.
pub(crate) const UNPRINTABLE: [&str; 2] = ["a\nb", "a`b"];

/// Returns the text of `recovery` that names its steps: the hint, or the
/// repair before the next step.
pub(crate) fn advice(recovery: &Recovery) -> String {
    if let Recovery::Hint(text) | Recovery::After { repair: text, .. } = recovery {
        return text.clone();
    }
    panic!("{recovery:?} names no step in words")
}

/// Returns the command line that `recovery` runs, at once or after its
/// repair, as crumbkit renders it against mxv's command tree, between
/// backticks as a `help:` line shows it.
pub(crate) fn run_line(recovery: &Recovery) -> String {
    let (Recovery::Run(call)
    | Recovery::After {
        then: Then::Run(call),
        ..
    }) = recovery
    else {
        panic!("{recovery:?} runs no command")
    };
    format!("`{}`", call.render(&mut Cli::command()).unwrap())
}

/// Returns the command line of another program that `recovery` runs, with
/// each word quoted as crumbkit quotes it, between backticks as a `help:`
/// line shows it. A program holds its name for crumbkit alone, so the
/// caller gives it as `name`.
pub(crate) fn program_line(recovery: &Recovery, name: &str) -> String {
    let Recovery::Program { args, .. } = recovery else {
        panic!("{recovery:?} runs no other program")
    };
    let words: Vec<&dyn super::Word> = args.iter().map(|arg| arg as &dyn super::Word).collect();
    super::pasted(super::line(name, &words), "no line")
}

/// Returns what a caller of `mxv add -w triage` with `words` gave.
pub(crate) fn given(words: &[&str]) -> Given {
    let line = ["mxv", "add", "-w", "triage"].iter().chain(words);
    let Verb::Add(args) = Cli::try_parse_from(line).unwrap().verb else {
        panic!("{words:?} are not words of mxv add")
    };
    Given::new(&args, "triage", words.contains(&"--dry-run"))
}

/// Returns whether `text` holds no command line of `program` between
/// backticks. It reads the text whole, as a value with a backtick would
/// make [`lines`] read the wrong spans.
pub(crate) fn holds_no_line(text: &str, program: &str) -> bool {
    !text.contains(&format!("`{program} "))
}

/// Returns whether `text` holds no command line of `program` between
/// backticks and does not print `value` as it is, so a value that no
/// command line prints appears in the text only escaped.
pub(crate) fn leaves_out(text: &str, program: &str, value: &str) -> bool {
    holds_no_line(text, program) && !text.contains(value)
}

/// Returns each text between backticks in `text` whose first word is
/// `program`.
pub(crate) fn lines<'a>(text: &'a str, program: &str) -> Vec<&'a str> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|span| span.split(' ').next() == Some(program))
        .collect()
}

/// Checks that `text` holds one command line of `expected[0]`'s program
/// between backticks for each item of `expected`, in order, and that sh,
/// bash, zsh and fish each read each of them back as that item's words. A
/// placeholder at the end of a line, such as `<BRANCH>`, is left out of
/// the check.
pub(crate) fn check_read_back(text: &str, expected: &[Vec<String>]) {
    let Some(program) = expected.first().and_then(|words| words.first()) else {
        return;
    };
    let found = lines(text, program);
    assert_eq!(found.len(), expected.len(), "{text}");
    let found: Vec<&str> = found
        .iter()
        .map(|line| match line.rsplit_once(' ') {
            Some((rest, last)) if last.starts_with('<') && last.ends_with('>') => rest,
            _ => line,
        })
        .collect();
    let cases: Vec<(&str, Vec<&str>)> = found
        .iter()
        .zip(expected)
        .map(|(line, words)| (*line, words.iter().map(String::as_str).collect()))
        .collect();
    let cases: Vec<(&str, &[&str])> = cases
        .iter()
        .map(|(line, words)| (*line, words.as_slice()))
        .collect();
    check_shell_words(&cases);
}

/// Verifies that each printed command line splits into its expected words
/// under sh, bash, zsh and fish.
#[expect(
    clippy::disallowed_methods,
    reason = "the test invokes installed shells to verify word splitting"
)]
pub(crate) fn check_shell_words(cases: &[(&str, &[&str])]) {
    let require_all = std::env::var_os("CRUMBKIT_EVERY_SHELL").is_some();
    for (shell, script) in [
        ("sh", "printf '%s\\0' \"$@\""),
        ("bash", "printf '%s\\0' \"$@\""),
        ("zsh", "printf '%s\\0' \"$@\""),
        ("fish", "printf '%s\\0' $argv"),
    ] {
        for &(line, expected) in cases {
            let eval = if shell == "fish" {
                format!("function __check; {script}; end; __check {line}")
            } else {
                format!("__check() {{ {script}; }}; __check {line}")
            };
            let ran = std::process::Command::new(shell)
                .args(["-c", &eval])
                .output();
            let output = match ran {
                Ok(output) => output,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && !require_all => {
                    break;
                }
                Err(error) => panic!("{shell}: {error}"),
            };
            assert!(
                output.status.success(),
                "{shell} failed on `{line}`: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = output.stdout.strip_suffix(&[0]).unwrap_or(&output.stdout);
            let words: Vec<&str> = if stdout.is_empty() && expected.is_empty() {
                Vec::new()
            } else {
                stdout
                    .split(|&b| b == 0)
                    .map(|part| std::str::from_utf8(part).unwrap())
                    .collect()
            };
            assert_eq!(words, expected, "{shell} split `{line}` unexpectedly");
        }
    }
}

/// Returns `words` as owned strings, for [`check_read_back`].
pub(crate) fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|&word| word.to_owned()).collect()
}
