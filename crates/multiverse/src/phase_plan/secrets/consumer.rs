//! What reads a secret, a unit or a declared task, and the name that its
//! entries of the secret grant file have.
//!
//! A unit's entries have the unit's name. A task's have a name that starts
//! with [`TASK_APP`], which the manifest reserves for mxv, so a unit's
//! approval never covers a task and a task's never covers a unit.

use std::fmt;

use phase::{AppName, MOST_NAME_BYTES};
use sha2::{Digest as _, Sha256};

use crate::manifest::TaskName;
use crate::phase_plan::{TASK_APP, Unrunnable, app_name};
use crate::printable::in_quotes;

/// How many hex digits of its SHA-256 a changed name gets: 128 bits, so that no
/// one finds two names of tasks whose entries are one.
const DIGITS: usize = 32;

/// A unit or a task that reads a secret. Its text is the name of a unit, or
/// `the task report`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Consumer {
    /// The unit with this name.
    Unit(String),
    /// A task of `[tasks.<name>]`.
    Task(Box<TaskConsumer>),
}

/// A task that reads a secret.
#[derive(Clone, Debug)]
pub struct TaskConsumer {
    /// The task's name.
    name: TaskName,
    /// The folder of the checkout that declares it, or `None` for the workspace
    /// manifest of a workspace with several.
    checkout: Option<String>,
    /// Whether the workspace has several checkouts, so that a text says which
    /// file declares the task.
    several: bool,
    /// The name of its entries.
    entry: AppName,
}

impl TaskConsumer {
    /// Returns the task `name` of the checkout in the folder `checkout`, or of
    /// the workspace manifest when it is `None`. `several` says that the
    /// workspace has several checkouts, and `shared` that another one of them is
    /// of the same repository, whose entries name the same source.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] when phase refuses the entry's name, which never
    /// happens for a task's name.
    pub(crate) fn new(
        name: TaskName,
        checkout: Option<String>,
        several: bool,
        shared: bool,
    ) -> Result<Self, Unrunnable> {
        let folder = checkout.as_deref().filter(|_| shared);
        let entry = task_app_name(&name, folder)?;
        Ok(Self {
            name,
            checkout,
            several,
            entry,
        })
    }

    /// Returns the task's name.
    #[must_use]
    pub const fn name(&self) -> &TaskName {
        &self.name
    }

    /// Returns the folder of the checkout that declares it, or `None` for the
    /// workspace manifest of a workspace with several.
    #[must_use]
    pub fn checkout(&self) -> Option<&str> {
        self.checkout.as_deref()
    }

    /// Returns the name of its entries in the secret grant file.
    pub(crate) const fn entry(&self) -> &AppName {
        &self.entry
    }
}

/// The folder counts only among several checkouts. A repository's one checkout
/// may have another folder in another workspace, and the approval is the same.
impl PartialEq for TaskConsumer {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.entry == other.entry
            && self.several == other.several
            && (!self.several || self.checkout == other.checkout)
    }
}

impl Eq for TaskConsumer {}

impl Consumer {
    /// Returns the task, or `None` for a unit.
    #[must_use]
    pub const fn task(&self) -> Option<&TaskConsumer> {
        match self {
            Self::Unit(_) => None,
            Self::Task(task) => Some(task),
        }
    }

    /// Returns the unit's name, or `None` for a task.
    #[must_use]
    pub fn unit(&self) -> Option<&str> {
        match self {
            Self::Unit(name) => Some(name),
            Self::Task(_) => None,
        }
    }

    /// Reports whether this is the unit `name`.
    #[must_use]
    pub fn is_unit(&self, name: &str) -> bool {
        self.unit() == Some(name)
    }

    /// Returns the name of its entries in the secret grant file.
    #[must_use]
    pub fn entry(&self) -> &str {
        match self {
            Self::Unit(name) => name,
            Self::Task(task) => task.entry.as_str(),
        }
    }

    /// Returns it for a sentence, such as `the unit api` or `the task report`.
    #[must_use]
    pub fn described(&self) -> String {
        match self {
            Self::Unit(name) => format!("the unit {name}"),
            Self::Task(_) => self.to_string(),
        }
    }
}

impl fmt::Display for Consumer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit(name) => formatter.write_str(name),
            Self::Task(task) => write!(formatter, "{task}"),
        }
    }
}

impl fmt::Display for TaskConsumer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "the task {}", self.name)?;
        match &self.checkout {
            _ if !self.several => Ok(()),
            Some(folder) => write!(formatter, " of the checkout {}", in_quotes(folder)),
            None => formatter.write_str(" of the workspace manifest"),
        }
    }
}

/// Returns the name of the entries of the task `task`: `mxv-task-<task>`. A
/// name that phase does not take, with an upper-case letter or too long, is
/// written in lower case and cut, and then gets [`DIGITS`] hex digits of its
/// SHA-256. So does a name that ends as such a name does, so that it is none
/// of another task, and the task of a checkout in the folder `folder`, which
/// the digits then cover too.
fn task_app_name(task: &TaskName, folder: Option<&str>) -> Result<AppName, Unrunnable> {
    let name = task.as_str();
    let plain = format!("{TASK_APP}-{name}");
    let changed = folder.is_some()
        || plain.len() > MOST_NAME_BYTES
        || name.chars().any(|letter| letter.is_ascii_uppercase())
        || ends_in_digits(name);
    if !changed {
        return app_name(&plain);
    }
    // No task's name holds a slash, so no folder makes another task's text.
    let hashed = folder.map_or_else(|| name.to_owned(), |folder| format!("{folder}/{name}"));
    let digest = Sha256::digest(hashed.as_bytes());
    let digits: String = digest
        .iter()
        .take(DIGITS / 2)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let most = MOST_NAME_BYTES.saturating_sub(DIGITS + 1);
    let kept: String = plain.to_ascii_lowercase().chars().take(most).collect();
    app_name(&format!("{kept}-{digits}"))
}

/// Reports whether `name` ends in a hyphen and [`DIGITS`] hex digits.
fn ends_in_digits(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(_, end)| {
        end.len() == DIGITS && end.chars().all(|digit| digit.is_ascii_hexdigit())
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Consumer, TaskConsumer};
    use crate::manifest::TaskName;

    /// Returns the name of the entries of the task `name` in the folder
    /// `folder` of a workspace whose checkouts are of one repository.
    fn entry(name: &str, folder: Option<&str>) -> String {
        let name = TaskName::new(name).unwrap();
        let task = TaskConsumer::new(name, folder.map(str::to_owned), true, true).unwrap();
        Consumer::Task(Box::new(task)).entry().to_owned()
    }

    #[test]
    fn the_app_name_of_a_task_fits_and_differs_for_names_that_differ_only_in_case() {
        assert_eq!(entry("report", None), "mxv-task-report");
        assert_eq!(entry("web_api-2", None), "mxv-task-web_api-2");
        let upper = entry("Report", None);
        assert!(upper.starts_with("mxv-task-report-"), "{upper}");

        let long = "a".repeat(63);
        let mut names = vec!["report", "Report", "REPORT", "rePort"];
        let ends = [format!("{long}a"), format!("{long}b"), format!("{long}A")];
        names.extend(ends.iter().map(String::as_str));
        // These two names share the first 8 hex digits of their SHA-256.
        let alike = ["18657", "42901"].map(|end| format!("{}{end}", "r".repeat(58)));
        names.extend(alike.iter().map(String::as_str));
        // A task that is named as another task's entry has another entry.
        let taken = upper.strip_prefix("mxv-task-").unwrap();
        names.push(taken);
        let mut entries: BTreeSet<String> = names.iter().map(|name| entry(name, None)).collect();
        assert!(entries.iter().all(|entry| entry.len() <= 64), "{entries:?}");
        assert_eq!(entries.len(), names.len(), "{entries:?}");

        for folder in ["app", "second", "App"] {
            assert!(entries.insert(entry("report", Some(folder))), "{folder}");
        }
    }

    #[test]
    fn a_task_names_its_file_only_among_several_checkouts() {
        let task = |checkout: Option<&str>, several: bool| {
            let name = TaskName::new("report").unwrap();
            let task =
                TaskConsumer::new(name, checkout.map(str::to_owned), several, false).unwrap();
            Consumer::Task(Box::new(task))
        };
        assert_eq!(task(Some("app"), false).described(), "the task report");
        assert_eq!(
            task(None, true).described(),
            "the task report of the workspace manifest"
        );
        // One checkout has the approval of its repository under any folder.
        assert_eq!(task(Some("app"), false), task(Some("app-2"), false));
        assert_ne!(task(Some("app"), true), task(Some("app-2"), true));
        let second = task(Some("se\u{202e}cond"), true);
        assert_eq!(
            second.to_string(),
            "the task report of the checkout \"se\\u{202e}cond\""
        );
        assert_eq!(second.entry(), "mxv-task-report");
        assert_eq!(Consumer::Unit("api".to_owned()).described(), "the unit api");
        assert!(!second.is_unit("mxv-task-report"));
    }
}
