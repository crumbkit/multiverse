//! What a word of a command means to the program that receives it: whether
//! a shell reads it, and which port placeholders it holds.

use std::path::Path;

/// The shells, which read `$NAME` and take a script after `-c`.
const SHELLS: &[&str] = &[
    "sh", "ash", "bash", "csh", "dash", "fish", "ksh", "mksh", "nu", "tcsh", "zsh",
];

/// The other programs that read `$NAME` themselves: `envsubst`, whose
/// argument names the variables that it replaces, and `just`, which puts its
/// arguments in the script of a recipe.
const OTHER_READERS: &[&str] = &["envsubst", "just"];

/// The start of a port placeholder.
const PLACEHOLDER: &str = "{port.";

/// Returns the place in `words` of the first program that reads `$NAME`
/// itself, which can follow a launcher, as in `env sh -c <script>`.
pub(super) fn reader_at(words: &[String]) -> Option<usize> {
    program_at(words, |name| {
        SHELLS.contains(&name) || OTHER_READERS.contains(&name)
    })
}

/// Returns the place in `words` of the first program whose name `is_one`
/// accepts.
fn program_at(words: &[String], is_one: impl Fn(&str) -> bool) -> Option<usize> {
    words.iter().position(|word| {
        Path::new(word)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(&is_one)
    })
}

/// Returns the place in `words` of the script that a shell takes after its
/// `-c`, which can stand with other letters, as in `-ec`.
pub(super) fn script_at(words: &[String]) -> Option<usize> {
    let mut rest = words
        .iter()
        .enumerate()
        .skip(program_at(words, |name| SHELLS.contains(&name))?)
        .skip(1);
    rest.by_ref().find(|(_, word)| {
        word.strip_prefix('-')
            .is_some_and(|letters| !letters.starts_with('-') && letters.contains('c'))
    })?;
    rest.find(|(_, word)| !word.starts_with(['-', '+']))
        .map(|(index, _)| index)
}

/// Returns each port of `ports` that `text` names as `{port.<name>}`. A
/// doubled brace is a literal one, as in a process's `env`, and `${` starts
/// a placeholder of the program's own.
pub(super) fn named_ports<'a>(text: &'a str, ports: &[String]) -> impl Iterator<Item = &'a str> {
    text.match_indices(PLACEHOLDER)
        .filter_map(move |(start, opening)| {
            let (before, rest) = text.split_at(start);
            let outside = before.trim_end_matches('{');
            let doubled = before.len().saturating_sub(outside.len()) % 2 == 1;
            if doubled || before.ends_with('$') {
                return None;
            }
            let (name, _) = rest.strip_prefix(opening)?.split_once('}')?;
            ports.iter().any(|port| port == name).then_some(name)
        })
}
