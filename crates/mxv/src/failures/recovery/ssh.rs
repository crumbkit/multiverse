//! The next step after ssh refuses a connection, and the check of a word
//! that such a step puts in a command.

use std::borrow::Cow;

use crumbkit::Recovery;
use multiverse::{SshRefusal, in_quotes};

use super::super::steps::retry_after;

/// Returns `word` when a shell reads it as it is written, and `None`
/// otherwise. An origin and its user name can be text that somebody else
/// wrote, so a command that a person can paste holds one only when it is
/// plain, and a placeholder such as `<HOST>` otherwise. A word with a `~`,
/// as in `git@git.sr.ht:~someone/app`, comes in single quotes, because some
/// shells expand a `~` or read it as a pattern.
pub(super) fn command_word(word: &str) -> Option<Cow<'_, str>> {
    let plain =
        |character: char| character.is_ascii_alphanumeric() || "@._+-:/%~".contains(character);
    (!word.starts_with('-') && word.chars().all(plain)).then(|| {
        if word.contains('~') {
            Cow::Owned(format!("'{word}'"))
        } else {
            Cow::Borrowed(word)
        }
    })
}

/// Returns what a person does about ssh's `refusal` to connect to `host`
/// as `login`, which is `user@host` or `host`, on `port`. A changed host key
/// may mean that someone stands between the person and the host, so its
/// advice never says to accept the new key without finding out why it
/// changed. The advice about a refused key names `ssh -G`, which prints the
/// agent that ssh uses for the host, and never `ssh-add`, which uses the
/// agent of `SSH_AUTH_SOCK` even when ssh's configuration names another. An
/// IPv6 address loses its brackets, which ssh takes only in a URL.
pub(super) fn ssh_recovery(
    host: &str,
    login: &str,
    port: Option<u16>,
    refusal: SshRefusal,
) -> Recovery {
    let bare = |text: &str| text.replace(['[', ']'], "");
    let (login, name) = (bare(login), bare(host));
    // The host alone is enough to check a host key, so a login that is not
    // plain gives way to its host before it gives way to a placeholder.
    let name = command_word(&name).unwrap_or(Cow::Borrowed("<HOST>"));
    let login = command_word(&login).unwrap_or_else(|| name.clone());
    let target = port.map_or_else(|| login.to_string(), |port| format!("-p {port} {login}"));
    // A known hosts file names a host on another port as `[host]:port`,
    // which a shell would read as a pattern unless it is quoted.
    let known = port.map_or_else(|| name.to_string(), |port| format!("'[{name}]:{port}'"));
    let stands = if name == "<HOST>" {
        ", replacing <HOST> with the host that the error names"
    } else {
        ""
    };
    let host = in_quotes(host);
    retry_after(match refusal {
        SshRefusal::AuthenticationFailed => format!(
            "run `ssh -G {target}` to see which agent ssh uses for {host}{stands}: its `identityagent` line names the agent's socket, `identityagent none` means ssh uses only the key files that its `identityfile` lines name, and no `identityagent` line means ssh uses the agent that SSH_AUTH_SOCK names; let a person check that this agent is unlocked and holds a key that {host} accepts, and approve the agent's prompt if it shows one"
        ),
        SshRefusal::HostKeyUnverified => format!(
            "let a person run `ssh {target}` in a terminal once{stands}, compare the fingerprint it shows with the one that {host} publishes, and answer yes if they match"
        ),
        SshRefusal::HostKeyChanged => format!(
            "the key of {host} differs from the one in your known hosts file; find out why before you trust it; only a person decides to remove the old key with `ssh-keygen -R {known}` and to connect once by hand with `ssh {target}`{stands}"
        ),
    })
}
