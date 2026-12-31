//! Runs a command at a pseudo-terminal that the `script` program opens, so
//! its standard input and standard error are both terminals, as they are
//! for a person who types the command.

use serde_json::Value;
use snapbox::cmd::Command;

/// Returns a `script` command that runs `words` at a pseudo-terminal,
/// prints nothing of its own and exits with the code of the command.
pub(crate) fn script(words: &[String]) -> Command {
    Command::new("script").args(script_args(words))
}

/// Returns the arguments of `script` that run `words` at a
/// pseudo-terminal, print nothing of `script`'s own and exit with the code
/// of the command.
#[cfg(target_os = "macos")]
pub(crate) fn script_args(words: &[String]) -> Vec<String> {
    ["-q", "-e", "/dev/null"]
        .into_iter()
        .map(str::to_owned)
        .chain(words.iter().cloned())
        .collect()
}

/// Returns the arguments of `script` that run `words` at a
/// pseudo-terminal, print nothing of `script`'s own and exit with the code
/// of the command. util-linux's `script` takes the command as one line of
/// shell, so each word is quoted.
#[cfg(not(target_os = "macos"))]
pub(crate) fn script_args(words: &[String]) -> Vec<String> {
    let line = words
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
        .collect::<Vec<_>>()
        .join(" ");
    vec![
        "-q".to_owned(),
        "-e".to_owned(),
        "-c".to_owned(),
        line,
        "/dev/null".to_owned(),
    ]
}

/// Returns `text`, what a terminal showed, without the echo of the end of its
/// input. macOS's `script` passes that end on, and the terminal shows it as
/// `^D` and two backspaces before what the command prints next.
pub(crate) fn without_echo(text: &str) -> String {
    text.replace("^D\u{8}\u{8}", "")
}

/// Returns the JSON document in `text`, what a command that printed one
/// document showed at the terminal, or panics naming `what`. The terminal
/// joins standard output and standard error and ends lines with a carriage
/// return, so the document is the text between the first brace and the last.
pub(crate) fn document(what: &str, text: &str) -> Value {
    let text = without_echo(text);
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        panic!("{what} printed no JSON document at the terminal: {text}");
    };
    serde_json::from_str(&text[start..=end])
        .unwrap_or_else(|error| panic!("{what} at the terminal: {error}: {text}"))
}
