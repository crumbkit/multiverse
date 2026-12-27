//! Helpers for the unit tests.

use std::path::Path;

use crate::question::Question;

/// Writes `text` to the file at `path`, as a person editing a config file
/// by hand would.
pub(crate) fn write(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the tests write files that a person would edit by hand"
    )]
    std::fs::write(path, text).unwrap();
}

/// A person at a terminal who answers mxv's questions with lines from a
/// script, through the crumbkit question that [`crate::ask`] puts to a
/// real person.
pub(crate) struct Answers {
    /// The run of mxv that asks.
    run: crumbkit::Run,
    /// The lines that the person types, in order.
    replies: std::io::Cursor<Vec<u8>>,
    /// What the questions showed on the terminal.
    shown: Vec<u8>,
}

impl Answers {
    /// Returns a person who types the lines of `replies` to the questions
    /// of a run of `mxv up`.
    pub(crate) fn new(replies: &str) -> Self {
        Self::of(&["mxv", "up"], replies)
    }

    /// Returns a person who types the lines of `replies` to the questions
    /// of a run of mxv with the command line `words`.
    pub(crate) fn of(words: &[&str], replies: &str) -> Self {
        let Ok((_, run)) =
            crumbkit::parse_from::<crate::Cli>(&crate::cli::TOOL, words.iter().copied())
        else {
            panic!("{words:?} does not parse");
        };
        Self {
            run,
            replies: std::io::Cursor::new(replies.as_bytes().to_vec()),
            shown: Vec::new(),
        }
    }

    /// Asks `question` through [`crate::answered`] and reports the answer.
    pub(crate) fn ask(&mut self, question: impl Into<Question>) -> bool {
        crate::answered(
            &mut self.run,
            &mut self.shown,
            &mut self.replies,
            &question.into(),
        )
    }

    /// Returns what the questions showed on the terminal.
    pub(crate) fn shown(&self) -> String {
        String::from_utf8(self.shown.clone()).unwrap()
    }

    /// Reports whether any reply is left unread.
    pub(crate) fn unread(&self) -> bool {
        usize::try_from(self.replies.position()).unwrap() < self.replies.get_ref().len()
    }
}
