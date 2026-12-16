//! Removing the sign-in details of an origin from what git said about it.
//!
//! git, ssh and curl each quote the origin in their own way. git decodes an
//! SSH or `git://` URL first and names `user:password@host` without a
//! scheme, curl quotes the URL as written, and git drops only the text
//! before the first `@`. A pattern that knows no origin cannot tell a
//! password with a space or an `@` from the words around it, so this module
//! looks for the details that mxv read from the origin.

use super::{GitRemote, RepoUrl, decoded, encoded};

impl GitRemote {
    /// Returns `said`, what git and the programs it starts printed about
    /// this origin, without the origin's sign-in details, which are left
    /// out as written, decoded and percent-encoded. The host and the rest
    /// of each line stay. An origin without sign-in details to hide gives
    /// `said` as it is.
    ///
    /// A password that is also a whole word of `said`, such as `denied`, is
    /// left out there too, unless [`GitRemote::url`] prints that word.
    pub(crate) fn without_sign_in_details(&self, said: &str) -> String {
        let RepoUrl::Remote { host, ssh_user, .. } = &self.url else {
            return said.to_owned();
        };
        let after = self
            .text
            .split_once("://")
            .map_or(self.text.as_str(), |(_, after)| after);
        // `read` refuses an `@` in the path, so the last one ends the user
        // information.
        let Some((info, _)) = after.rsplit_once('@') else {
            return said.to_owned();
        };
        if !self.dropped_password() {
            return said.to_owned();
        }
        let plain = decoded(info);
        let (user, password) = plain.split_once(':').unwrap_or((&plain, ""));
        let written = info.split_once(':').unwrap_or((info, ""));
        let mut whole = vec![
            info.to_owned(),
            plain.clone(),
            format!("{}:{}", encoded(user), encoded(password)),
        ];
        let mut words = vec![written.1.to_owned(), password.to_owned(), encoded(password)];
        if ssh_user.is_none() {
            words.extend([written.0.to_owned(), user.to_owned(), encoded(user)]);
        }
        // git decodes the URL before it looks for the path, so a `/` in the
        // password ends the host there, and ssh names a part of the
        // password as the host or the port.
        if let Some((start, _)) = plain.split_once('/') {
            whole.push(start.to_owned());
            words.extend(password.split(['/', '@', ':']).map(str::to_owned));
        }
        longest_first(&mut whole);
        longest_first(&mut words);
        let mut out = said.to_owned();
        for details in &whole {
            out = without_word(&out, &format!("{details}@"));
            out = without_word(&out, details);
        }
        out = out
            .split_inclusive('\n')
            .map(|line| without_login(line, host, [written.0, user], ssh_user.as_deref()))
            .collect();
        let shown = self.url.to_string();
        for word in words {
            if without_word(&shown, &word) == shown {
                out = without_word(&out, &word);
            }
        }
        out
    }
}

/// Sorts `parts` so that a part comes before each shorter part it holds.
fn longest_first(parts: &mut [String]) {
    parts.sort_by_key(|part| std::cmp::Reverse(part.len()));
}

/// Returns `line` without the login before each `@host` that is left in
/// it, unless the login is `kept`, the SSH user name that mxv prints. The
/// login starts at the first of `users` that a `:` follows, or else after
/// the last `://`, or else after the last white space. It covers a
/// password that a program changed, as ssh prints each byte that is not
/// ASCII as `\303`, and one that git cut at its first `@`.
fn without_login(line: &str, host: &str, users: [&str; 2], kept: Option<&str>) -> String {
    let at_host = format!("@{}", host.to_ascii_lowercase());
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.to_ascii_lowercase().find(&at_host) {
        let (before, after) = rest.split_at(at);
        let named = users
            .iter()
            .filter(|user| !user.is_empty())
            .filter_map(|user| find_word(before, &format!("{user}:")))
            .min();
        let start = named
            .or_else(|| before.rfind("://").map(|index| index + 3))
            .or_else(|| {
                before
                    .char_indices()
                    .rfind(|(_, character)| character.is_whitespace())
                    .map(|(index, character)| index + character.len_utf8())
            })
            .unwrap_or(0);
        let (text, login) = before.split_at(start);
        out.push_str(text);
        let (host, tail) = after.split_at(at_host.len());
        if kept == Some(login) {
            out.push_str(login);
            out.push_str(host);
        } else {
            out.push_str(host.trim_start_matches('@'));
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Returns `text` without each `word` in it that no letter or digit
/// continues, as [`find_word`] finds it.
fn without_word(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = find_word(rest, word) {
        let (before, found) = rest.split_at(index);
        out.push_str(before);
        rest = found.get(word.len()..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// Returns where `word` first stands in `text` as a word of its own: no
/// letter or digit of `text` continues a letter or digit at either end of
/// it. An empty `word` stands nowhere.
fn find_word(text: &str, word: &str) -> Option<usize> {
    let first = word.chars().next()?.is_alphanumeric();
    let last = word.chars().next_back()?.is_alphanumeric();
    text.match_indices(word)
        .find(|(index, _)| {
            let (before, found) = text.split_at(*index);
            let after = found.get(word.len()..).unwrap_or_default();
            !(first
                && before
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
                || last && after.chars().next().is_some_and(char::is_alphanumeric))
        })
        .map(|(index, _)| index)
}
