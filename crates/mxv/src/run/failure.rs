//! Why `mxv run` cannot choose its task, as a failure with a code and a next
//! step.

use std::fmt;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery};
use multiverse::in_quotes;

use crate::question::listed;
use crate::run_failures::{TASK_AMBIGUOUS, TASK_UNKNOWN};

/// A failure of `mxv run` to choose its task.
#[derive(Debug, Failure)]
pub(crate) enum TaskFailure {
    /// The workspace has no task with the name.
    #[failure(
        code = TASK_UNKNOWN,
        recovery = Recovery::Run(Call::new(&["run"]).value("workspace", workspace)),
        field(
            workspace = workspace,
            task = task,
            names = FieldValue::list(names.iter())
        )
    )]
    Unknown {
        /// The workspace's name.
        workspace: String,
        /// The name that the command line gave.
        task: String,
        /// The names of the tasks that the workspace has.
        names: Vec<String>,
        /// Whether mise could not be asked about a checkout, so the names
        /// may lack its tasks.
        mise_unasked: bool,
    },
    /// Several checkouts hold a task with the name.
    #[failure(forward)]
    Ambiguous(SharedTask),
    /// The caller passed `--json`, and a task's output is the task's own.
    #[failure(
        code = crumbkit::codes::CLI_USAGE,
        hint = "run the command without --json to read the task's output",
        field(argument = "--json")
    )]
    JsonRefused,
}

impl fmt::Display for TaskFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown {
                workspace,
                task,
                names,
                mise_unasked,
            } => {
                write!(
                    formatter,
                    "the workspace {workspace} has no task named {}",
                    in_quotes(task)
                )?;
                if names.is_empty() {
                    formatter.write_str(", and it has no tasks")?;
                } else {
                    write!(formatter, "; its tasks are {}", listed(names))?;
                }
                if *mise_unasked {
                    formatter.write_str(
                        "; mxv could not ask mise for a checkout's tasks, because mise is not installed or the checkout's directory is gone",
                    )?;
                }
                Ok(())
            }
            Self::Ambiguous(shared) => write!(formatter, "{shared}"),
            Self::JsonRefused => formatter.write_str(
                "--json is not available, because mxv run hands the terminal to the task",
            ),
        }
    }
}

impl std::error::Error for TaskFailure {}

/// A name of a task that several checkouts of a workspace hold. It offers
/// one run for each checkout, which `#[derive(Failure)]` cannot count, so
/// the impl is written by hand.
#[derive(Debug)]
pub(crate) struct SharedTask {
    /// The workspace's name.
    pub(crate) workspace: String,
    /// The name that the command line gave.
    pub(crate) task: String,
    /// The words after the name, which belong to the task, so a step that
    /// left them out would run it otherwise than the caller asked.
    pub(crate) words: Vec<String>,
    /// The folders of the checkouts that hold it.
    pub(crate) checkouts: Vec<String>,
}

impl SharedTask {
    /// Returns the step that runs the task in the folder `checkout`, or with
    /// the placeholder of `--repo` when there is no folder.
    fn run_in(&self, checkout: Option<&String>) -> Recovery {
        let run = Call::new(&["run"]).value("workspace", &self.workspace);
        let run = match checkout {
            Some(checkout) => run.value("repo", checkout),
            None => run.arg("repo"),
        };
        Recovery::Run(
            self.words
                .iter()
                .fold(run.value("words", &self.task), |run, word| {
                    run.value("words", word)
                }),
        )
    }
}

impl fmt::Display for SharedTask {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the task {} is in several checkouts: {}",
            in_quotes(&self.task),
            listed(&self.checkouts)
        )
    }
}

impl std::error::Error for SharedTask {}

impl Failure for SharedTask {
    fn code(&self) -> Code<'_> {
        TASK_AMBIGUOUS
    }

    fn recovery(&self) -> Recovery {
        self.run_in(self.checkouts.first())
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.checkouts
            .iter()
            .skip(1)
            .map(|checkout| self.run_in(Some(checkout)))
            .collect()
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![
            Field::new("workspace", &self.workspace),
            Field::new("task", &self.task),
            Field::new("checkouts", FieldValue::list(self.checkouts.iter())),
        ]
    }
}
