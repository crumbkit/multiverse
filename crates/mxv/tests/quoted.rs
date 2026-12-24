//! The check that each value that mxv did not write itself reaches a text
//! through one of [`HELPERS`], which put it in quotation marks.
//!
//! The test reads the sources of `mxv`, `multiverse`, `mxv-phase` and
//! `mxv-services` and finds each value that `format!`, `write!`, `print!` and
//! their kin interpolate, and each value that `push_str` and `write_str`
//! append. A value passes when it goes through a helper, when the function
//! bound its name to a helper's result, when it is a constant and when it is a
//! length. Each other one stands in `tests/quoted/places.txt` with the class
//! that says why it needs no helper, one line for each expression of a file: the
//! file, the class, how often the file has the expression, and the expression. A
//! new expression, or a known one at one more place, fails the test, and the
//! person who adds it puts it through [`multiverse::in_quotes`] or adds the
//! line with its class.
//!
//! The test reads text and no types. It does not see that an expression of the
//! list holds another value than before, that a field a listed sentence prints
//! is filled elsewhere, or a text that `+` or `join` builds. It reads no value
//! of a `crumbkit::Call`, which crumbkit quotes for a shell, and no JSON field.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the test reads the sources of the crates"
)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The functions whose result holds a value between quotation marks. The two
/// of names, `quoted` and `quoted_path`, leave out a value that is no name or
/// path, and `brief` and `consumer_shown` pass on to another one. The two of
/// mxv's own commands, `ticked` and `left_to_person`, put a command line between
/// backticks, which quotes each value for a shell and leaves out one that holds
/// a backtick or a character that no terminal shows.
const HELPERS: &[&str] = &[
    "in_quotes",
    "each_in_quotes",
    "path_in_quotes",
    "in_kind_quotes",
    "in_code",
    "seen",
    "listed",
    "brief",
    "quoted",
    "quoted_path",
    "consumer_shown",
    "ticked",
    "left_to_person",
];

/// The macros that interpolate, each with whether it writes to its first
/// argument.
const MACROS: &[(&str, bool)] = &[
    ("format", false),
    ("format_args", false),
    ("print", false),
    ("println", false),
    ("eprint", false),
    ("eprintln", false),
    ("write", true),
    ("writeln", true),
];

/// The methods that append a text.
const APPENDS: &[&str] = &["push_str", "write_str"];

/// The classes of `places.txt`, each with why a value of it needs no helper.
const CLASSES: &[(&str, &str)] = &[
    (
        "words",
        "a constant word of mxv, or a text that mxv builds at another place of these sources",
    ),
    (
        "name",
        "a name, an id, a host or an address, whose type or check allows letters, digits and a few of - _ . : / only",
    ),
    (
        "text",
        "the Display of a type that takes most characters, such as a task name of mise or a JSON pointer; each sentence puts it in quotation marks",
    ),
    ("number", "a number, a size, an age or a count"),
    (
        "system",
        "the words of the operating system or of the standard library for an error or an exit",
    ),
    (
        "value",
        "part of a value that is no text for a reader, such as a path, a key, SQL, a URL or a file that mxv writes",
    ),
    (
        "item",
        "an item that mxv compares or stores as it is, or a cell of a table; each sentence that shows an item puts it in quotation marks",
    ),
    ("test", "code that only the tests of the crate run"),
];

/// The byte that stands for a byte of a string or character literal.
const LITERAL: u8 = 1;

/// Returns where the literal or comment at `at` ends, and whether it is a
/// comment, or `None` when none starts there.
fn skipped(source: &[u8], at: usize) -> Option<(usize, bool)> {
    let rest = &source[at..];
    let find = |from: usize, what: &[u8]| {
        let found = source[from..]
            .windows(what.len())
            .position(|part| part == what);
        found.map_or(source.len(), |found| from + found + what.len())
    };
    if rest.starts_with(b"//") {
        let end = source[at..].iter().position(|byte| *byte == b'\n');
        return Some((end.map_or(source.len(), |end| at + end), true));
    }
    if rest.starts_with(b"/*") {
        return Some((find(at + 2, b"*/"), true));
    }
    let word = at > 0 && (source[at - 1].is_ascii_alphanumeric() || source[at - 1] == b'_');
    if rest[0] == b'r' && !word {
        let hashes = rest[1..].iter().take_while(|byte| **byte == b'#').count();
        if rest.get(1 + hashes) == Some(&b'"') {
            let mut end = vec![b'"'];
            end.resize(1 + hashes, b'#');
            return Some((find(at + hashes + 2, &end), false));
        }
    }
    let quote = rest[0];
    if quote == b'"' {
        let mut end = 1;
        while rest[end] != b'"' {
            end += if rest[end] == b'\\' { 2 } else { 1 };
        }
        return Some((at + end + 1, false));
    }
    if quote == b'\'' {
        // A lifetime has no second quotation mark after one character.
        let text = std::str::from_utf8(&rest[1..rest.len().min(16)])
            .or_else(|error| std::str::from_utf8(&rest[1..=error.valid_up_to()]))
            .unwrap();
        let mut characters = text.char_indices();
        let first = characters.next()?.1;
        let end = if first == '\\' {
            text[2..].find('\'').map(|end| end + 2)
        } else {
            characters
                .next()
                .filter(|(_, next)| *next == '\'')
                .map(|(end, _)| end)
        };
        return end.map(|end| (at + 1 + end + 1, false));
    }
    None
}

/// Returns `source` with [`LITERAL`] for each byte of a literal, and without
/// its comments and its test code, every other byte in its place.
fn mask(source: &str) -> Vec<u8> {
    let bytes = source.as_bytes();
    let mut mask = bytes.to_vec();
    let mut at = 0;
    while at < bytes.len() {
        let Some((end, comment)) = skipped(bytes, at) else {
            at += 1;
            continue;
        };
        mask[at..end].fill(if comment { b' ' } else { LITERAL });
        at = end;
    }
    let marker = b"#[cfg(test)]";
    let mut from = 0;
    while let Some(found) = position(&mask, from, marker) {
        let start = found + marker.len();
        let item = (start..mask.len()).find(|at| b"{;".contains(&mask[*at]));
        let item = item.unwrap_or(mask.len() - 1);
        let end = if mask[item] == b'{' {
            closing(&mask, item)
        } else {
            item
        };
        mask[found..=end].fill(b' ');
        from = end;
    }
    mask
}

/// Returns where `what` next starts in `mask`, at `from` or later.
fn position(mask: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let found = mask[from..]
        .windows(what.len())
        .position(|part| part == what);
    found.map(|found| from + found)
}

/// Returns where the bracket that opens at `at` closes.
fn closing(mask: &[u8], at: usize) -> usize {
    let mut depth = 0;
    for (index, byte) in mask.iter().enumerate().skip(at) {
        if b"([{".contains(byte) {
            depth += 1;
        } else if b")]}".contains(byte) {
            depth -= 1;
            if depth == 0 {
                return index;
            }
        }
    }
    panic!("a bracket does not close");
}

/// Returns the arguments between `from` and `to`, each as its range.
fn arguments(mask: &[u8], from: usize, to: usize) -> Vec<(usize, usize)> {
    let (mut found, mut start, mut depth) = (Vec::new(), from, 0);
    for (at, byte) in mask.iter().enumerate().take(to).skip(from) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                found.push((start, at));
                start = at + 1;
            }
            _ => {}
        }
    }
    found.push((start, to));
    let filled = |(from, to): &(usize, usize)| !mask[*from..*to].trim_ascii().is_empty();
    found.retain(filled);
    found
}

/// Returns the text that the string literal `text` writes, or `None` when
/// `text` is another expression. It leaves an escape as it is, because none
/// changes what is interpolated.
fn literal(text: &str) -> Option<&str> {
    let text = text.trim().trim_start_matches('r').trim_matches('#');
    let text = text.strip_prefix('"')?.strip_suffix('"')?;
    Some(text)
}

/// Returns `text` on one line.
fn on_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns the expressions that a macro with `arguments` interpolates.
fn interpolated(arguments: &[&str]) -> Vec<String> {
    let Some((first, rest)) = arguments.split_first() else {
        return Vec::new();
    };
    let Some(text) = literal(first) else {
        return vec![on_one_line(first)];
    };
    let mut named = BTreeMap::new();
    let mut placed = Vec::new();
    for argument in rest {
        let argument = on_one_line(argument);
        let parts = argument.split_once(" = ").filter(|(name, _)| is_word(name));
        if let Some((name, value)) = parts {
            named.insert(name.to_owned(), value.to_owned());
        } else {
            placed.push(argument);
        }
    }
    let (mut found, mut next) = (Vec::new(), 0);
    let text = text.replace("{{", "").replace("}}", "");
    // An escape such as `\u{1b}` is no placeholder.
    for part in text.split('{').zip(text.split('{').skip(1)) {
        if part.0.ends_with("\\u") {
            continue;
        }
        let inside = part.1.split('}').next().unwrap_or_default();
        let (name, format) = inside.split_once(':').unwrap_or((inside, ""));
        let mut value = if name.is_empty() {
            next += 1;
            placed[next - 1].clone()
        } else if let Ok(index) = name.parse::<usize>() {
            placed[index].clone()
        } else {
            named.get(name).cloned().unwrap_or_else(|| name.to_owned())
        };
        if format.contains('?') {
            value.push_str(":?");
        }
        found.push(value);
    }
    found
}

/// Reports whether `text` is one identifier.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Reports whether `expression` calls one of [`HELPERS`].
fn is_helped(expression: &str) -> bool {
    let call = expression.trim_start_matches(['&', '*', '(']);
    let Some((path, _)) = call.split_once('(') else {
        return false;
    };
    let mut parts = path.rsplit("::");
    parts.next().is_some_and(|name| HELPERS.contains(&name)) && parts.all(is_word)
}

/// Reports whether `expression` is a constant or a length.
fn is_plain(expression: &str) -> bool {
    let name = expression.trim_start_matches('&').rsplit("::").next();
    let constant = name.is_some_and(|name| {
        name.len() > 1
            && name
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_uppercase())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
    });
    let length = [".len()", ".count()", ".as_secs()", ".as_millis()"];
    constant || length.iter().any(|end| expression.ends_with(end))
}

/// How a function binds a name.
enum Binding {
    /// `let name = value`, with where the value starts.
    Let(usize),
    /// A pattern of `let`, `for`, `match` or a closure, or an assignment.
    Other,
}

/// Returns where the last whole word `word` starts in `mask`, before `at`.
fn last_word(mask: &[u8], at: usize, word: &str) -> Option<usize> {
    let edge =
        |byte: Option<&u8>| byte.is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_');
    let mut starts = (0..at.saturating_sub(word.len() - 1)).rev();
    starts.find(|start| {
        mask[*start..].starts_with(word.as_bytes())
            && edge(start.checked_sub(1).map(|before| &mask[before]))
            && edge(mask.get(start + word.len()))
    })
}

/// Returns how the occurrence of a name between `at` and `end` of `mask` binds
/// it, or `None` when it reads the name.
fn binding(mask: &[u8], at: usize, end: usize) -> Option<Binding> {
    let before = mask[..at].trim_ascii_end();
    let after = mask[end..].trim_ascii_start();
    let bound = before
        .strip_suffix(b"mut")
        .unwrap_or(before)
        .trim_ascii_end();
    let plain = after.starts_with(b"=") && !after.starts_with(b"==") && !after.starts_with(b"=>");
    if last_word(bound, bound.len(), "let").is_some_and(|start| start + 3 == bound.len())
        && (plain || after.starts_with(b":"))
    {
        let equals = position(mask, end, b"=")?;
        return Some(Binding::Let(equals + 1));
    }
    let without =
        |from: usize, bytes: &[u8]| !mask[from..at].iter().any(|byte| bytes.contains(byte));
    let pattern = last_word(mask, at, "let").is_some_and(|start| without(start, b"=;"));
    let each = last_word(mask, at, "for").is_some_and(|start| {
        without(start, b";{") && last_word(&mask[start..at], at - start, "in").is_none()
    });
    let bar = mask[..at].iter().rposition(|byte| *byte == b'|');
    let closure = bar.is_some_and(|bar| {
        let opens = mask[..bar].trim_ascii_end();
        without(bar, b";{}")
            && (opens.ends_with(b"move") || opens.last().is_some_and(|byte| b"(,=".contains(byte)))
    });
    let stops = mask[end..]
        .windows(2)
        .find(|pair| *pair == b"=>" || b";{".contains(&pair[0]));
    let arm = stops == Some(b"=>".as_slice());
    (plain || pattern || each || closure || arm).then_some(Binding::Other)
}

/// Reports whether the binding at `at` of `mask` still holds at its end: no
/// block that holds it has closed, and for a binding `of_block`, neither has
/// the block that follows it.
fn holds(mask: &[u8], at: usize, of_block: bool) -> bool {
    let mut depth = 0_i32;
    for byte in &mask[at..] {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth < 0 || of_block && depth == 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// Reports whether `body`, a function up to the place of the value with the
/// mask `mask`, binds `expression` to the result of a helper there. The last
/// binding whose block is still open counts, and one that is no plain `let`
/// counts as another value.
fn is_bound(mask: &[u8], body: &str, expression: &str) -> bool {
    let name = expression.trim_start_matches(['&', '*']);
    if !is_word(name) {
        return false;
    }
    let mut before = mask.len();
    while let Some(at) = last_word(mask, before, name) {
        before = at;
        if mask[..at].ends_with(b".") {
            continue;
        }
        match binding(mask, at, at + name.len()) {
            Some(Binding::Let(value)) if holds(mask, at, false) => {
                return is_helped(body[value..].trim_start());
            }
            Some(Binding::Other) if holds(mask, at, true) => return false,
            _ => {}
        }
    }
    false
}

/// Returns the line and the expression of each value of `source` that goes
/// into a text without a helper.
fn unhelped(source: &str) -> Vec<(usize, String)> {
    let mask = mask(source);
    let mut found = Vec::new();
    let mut function = 0;
    let mut at = 0;
    while at < mask.len() {
        let letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        if !letter(mask[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < mask.len() && letter(mask[at]) {
            at += 1;
        }
        let word = &source[start..at];
        if word == "fn" {
            function = start;
            continue;
        }
        let writes = MACROS
            .iter()
            .find(|(name, _)| *name == word && mask.get(at) == Some(&b'!'));
        let appends = APPENDS.contains(&word) && mask.get(at) == Some(&b'(');
        let values = if let Some((_, writes)) = writes {
            let Some(open) = mask
                .get(at + 1)
                .filter(|byte| b"([{".contains(byte))
                .map(|_| at + 1)
            else {
                continue;
            };
            let ranges = arguments(&mask, open + 1, closing(&mask, open));
            let texts: Vec<&str> = ranges
                .iter()
                .map(|(from, to)| &source[*from..*to])
                .collect();
            interpolated(&texts[usize::from(*writes).min(texts.len())..])
        } else if appends {
            let text = on_one_line(&source[at + 1..closing(&mask, at)]);
            let text = text.trim_end_matches(',');
            let known =
                literal(text).is_some() || text.trim_start_matches('&').starts_with("format!");
            if known {
                Vec::new()
            } else {
                vec![text.to_owned()]
            }
        } else {
            continue;
        };
        let body = &source[function..start];
        let line = source[..start].matches('\n').count() + 1;
        let left = values.into_iter();
        let left = left.filter(|value| {
            !is_helped(value) && !is_plain(value) && !is_bound(&mask[function..start], body, value)
        });
        found.extend(left.map(|value| (line, value)));
    }
    found
}

/// Returns the sources below `directory` that are no test, in order.
fn sources(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(directory).unwrap();
    let mut entries: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if name != "tests" {
                found.extend(sources(&path));
            }
        } else if name.ends_with(".rs")
            && !["tests.rs", "testing.rs"].contains(&name)
            && !name.ends_with("_tests.rs")
        {
            found.push(path);
        }
    }
    found
}

/// Returns the places of the list, by file and expression, each with its
/// class and its number.
fn listed() -> BTreeMap<(String, String), (String, usize)> {
    let lines = include_str!("quoted/places.txt").lines();
    lines
        .map(|line| {
            let fields: Vec<&str> = line.splitn(4, " | ").collect();
            let [file, class, count, expression] = fields[..] else {
                panic!("{line:?} is no line of the list");
            };
            let count = count.parse().unwrap();
            (
                (file.to_owned(), expression.to_owned()),
                (class.to_owned(), count),
            )
        })
        .collect()
}

#[test]
fn each_value_that_mxv_did_not_write_goes_through_a_helper_or_stands_in_the_list() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut places: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for name in ["multiverse", "mxv", "phase", "services"] {
        for path in sources(&crates.join(name).join("src")) {
            let file = path
                .strip_prefix(crates)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            for (line, expression) in unhelped(&std::fs::read_to_string(&path).unwrap()) {
                places
                    .entry((file.clone(), expression))
                    .or_default()
                    .push(line);
            }
        }
    }
    let listed = listed();
    let mut faults = String::new();
    for ((file, expression), lines) in &places {
        let known = listed.get(&(file.clone(), expression.clone()));
        let known = known.map_or(0, |(_, count)| *count);
        if lines.len() != known {
            writeln!(
                faults,
                "{file} | ? | {} | {expression} (at {lines:?}, listed {known})",
                lines.len()
            )
            .unwrap();
        }
    }
    for ((file, expression), (class, _)) in &listed {
        if !CLASSES.iter().any(|(name, _)| name == class) {
            writeln!(faults, "{file}: {expression}: {class:?} is no class").unwrap();
        }
        if !places.contains_key(&(file.clone(), expression.clone())) {
            writeln!(
                faults,
                "{file}: {expression}: the list names it, and the file has it no longer"
            )
            .unwrap();
        }
    }
    let classes: Vec<String> = CLASSES
        .iter()
        .map(|(name, why)| format!("  {name}: {why}"))
        .collect();
    assert!(
        faults.is_empty(),
        "put each value that mxv did not write through `in_quotes`, or give it a line in tests/quoted/places.txt with its class:\n{}\n{faults}",
        classes.join("\n")
    );
}

#[test]
fn the_check_finds_a_value_that_goes_through_no_helper() {
    for (body, left) in [
        (r#"format!("the branch {branch}")"#, vec!["branch"]),
        (r#"format!("the branch {}", in_quotes(branch))"#, vec![]),
        (
            r#"format!("the branch {b}", b = crate::printable::in_quotes(branch))"#,
            vec![],
        ),
        (r#"let branch = in_quotes(b); format!("{branch}")"#, vec![]),
        (
            r#"let branch = in_quotes(b); let branch = b; format!("{branch}")"#,
            vec!["branch"],
        ),
        (
            r#"if x { let a = in_quotes(b); } format!("{a}")"#,
            vec!["a"],
        ),
        (
            r#"let a = in_quotes(b); if x { let a = b; } format!("{a}")"#,
            vec![],
        ),
        (r#"let a = in_quotes(b); if x { format!("{a}"); }"#, vec![]),
        (
            r#"let a = in_quotes(b); for a in c { format!("{a}"); } format!("{a}")"#,
            vec!["a"],
        ),
        (
            r#"let a = in_quotes(b); c.map(|a| format!("{a}"))"#,
            vec!["a"],
        ),
        (
            r#"let a = in_quotes(b); if let Some(a) = c { format!("{a}"); }"#,
            vec!["a"],
        ),
        (
            r#"let a = in_quotes(b); let (a, c) = d; format!("{a}")"#,
            vec!["a"],
        ),
        (
            r#"let a = in_quotes(b); match c { Some(a) => format!("{a}"), }"#,
            vec!["a"],
        ),
        (
            r#"let mut a = in_quotes(b); a = c; format!("{a}")"#,
            vec!["a"],
        ),
        (
            r#"write!(f, "{} {:?} {{x}}", a.b(c, d), e)"#,
            vec!["a.b(c, d)", "e:?"],
        ),
        (r#"write!(f, "{0} \u{1b} {0}", a)"#, vec!["a", "a"]),
        (r#"writeln!(f, r"{name} and {MOST}")"#, vec!["name"]),
        (
            r#"text.push_str(&origin); text.push_str("{x}")"#,
            vec!["&origin"],
        ),
        (
            r#"/* format!("{a}") */ let c = '"'; print!("{}", items.len())"#,
            vec![],
        ),
        (
            "// format!(\"{a}\")\nlet x: &'a str = \"format!({b})\";",
            vec![],
        ),
        (
            r#"println!(concat!("{a}", "b"))"#,
            vec![r#"concat!("{a}", "b")"#],
        ),
    ] {
        let source = format!(
            "fn told() {{ {body}; }}\n#[cfg(test)]\nmod tests {{ fn f() {{ format!(\"{{z}}\"); }} }}\n"
        );
        let found: Vec<String> = unhelped(&source)
            .into_iter()
            .map(|(_, value)| value)
            .collect();
        assert_eq!(found, left, "{body}");
    }
}
