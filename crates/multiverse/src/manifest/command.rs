//! A program and its arguments, which a process, a build, a task or a
//! secret's check runs, and the reasons that a list of words is not one.

/// A program and its arguments, as separate values that no shell reads.
/// It always holds a program, because [`Command::new`] is the only way to
/// make one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command(Vec<String>);

/// The reason that a list of words is not a [`Command`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BadCommand {
    /// The list holds no words, so it has no program.
    Empty,
    /// The first word, which is the program, is empty.
    EmptyProgram,
}

impl Command {
    /// Returns the command of `words`, whose first word is the program.
    ///
    /// # Errors
    ///
    /// Returns [`BadCommand::Empty`] when `words` is empty and
    /// [`BadCommand::EmptyProgram`] when its first word is empty.
    pub fn new(words: Vec<String>) -> Result<Self, BadCommand> {
        match words.first() {
            None => Err(BadCommand::Empty),
            Some(program) if program.is_empty() => Err(BadCommand::EmptyProgram),
            Some(_) => Ok(Self(words)),
        }
    }

    /// Returns the program and its arguments.
    #[must_use]
    pub fn words(&self) -> &[String] {
        &self.0
    }
}

/// The key of a manifest that holds a command, which a refusal names.
#[derive(Clone, Copy)]
pub(super) enum CommandKey {
    /// The `argv` of a process or a task.
    Argv,
    /// The `build` of a process.
    Build,
    /// The `check` of a secret.
    Check,
}

impl BadCommand {
    /// Returns the sentence that refuses the command under `key` of
    /// `holder`, such as "the task `test`", which the caller quotes.
    pub(super) fn sentence(self, holder: &str, key: CommandKey) -> String {
        let (article, key) = match key {
            CommandKey::Argv => ("an", "argv"),
            CommandKey::Build => ("a", "build"),
            CommandKey::Check => ("a", "check"),
        };
        match self {
            Self::Empty => {
                format!("{holder} has an empty {key}, which needs at least the program")
            }
            Self::EmptyProgram => {
                format!("{holder} has {article} {key} whose first word, the program, is empty")
            }
        }
    }
}
