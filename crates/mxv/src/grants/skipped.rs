//! What `mxv grant` left out, and why.

use std::collections::BTreeSet;

use multiverse::{GrantRepository, TaskConsumer, in_quotes, printable};
use schemars::JsonSchema;
use serde::Serialize;

use super::{and_list, called};
use crate::archive::counted;

/// A workspace, or one task or one repository's secrets of it, that `mxv grant`
/// left out, and why.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct Skipped {
    /// The workspace's name.
    pub(super) workspace: String,
    /// The task that was left out alone, because its secrets cannot be planned.
    /// Without it and `repository`, the whole workspace was left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) task: Option<String>,
    /// The repository, or the workspace itself, whose secrets alone were left
    /// out, because its secret grant file cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repository: Option<String>,
    /// Why it was left out, such as the error of its manifest.
    pub(super) reason: String,
    /// What the text names, such as `cart` or `the task report of cart`.
    #[serde(skip)]
    shown: String,
}

impl Skipped {
    /// Returns the workspace `workspace`, left out because of `reason`.
    pub(super) fn whole(workspace: String, reason: String) -> Self {
        Self {
            shown: workspace.clone(),
            workspace,
            task: None,
            repository: None,
            reason,
        }
    }

    /// Returns the task `task` of the workspace `workspace`, left out alone
    /// because of `reason`.
    pub(super) fn of_task(workspace: String, task: &TaskConsumer, reason: String) -> Self {
        Self {
            shown: format!("{task} of {workspace}"),
            workspace,
            task: Some(task.name().to_string()),
            repository: None,
            reason,
        }
    }

    /// Returns the secrets of `repository` in the workspace `workspace`, left out
    /// alone because of `reason`.
    pub(super) fn of_secrets(
        workspace: String,
        repository: &GrantRepository,
        reason: String,
    ) -> Self {
        let name = called(repository, &|name| in_quotes(name));
        Self {
            shown: format!("the secrets of {name} in {workspace}"),
            workspace,
            task: None,
            repository: Some(repository.repository().to_owned()),
            reason,
        }
    }

    /// Returns the line that names what was left out and why, with the control
    /// characters of both escaped.
    pub(super) fn line(&self) -> String {
        format!(
            "Skipped {}: {}",
            printable(&self.shown),
            printable(&self.reason)
        )
    }
}

/// Returns how many whole workspaces were left out, and what was left out in
/// words, such as `1 workspace and 2 tasks`.
pub(super) fn left_out(skipped: &[Skipped]) -> (usize, String) {
    let count = |alone: fn(&Skipped) -> bool| {
        let rows = skipped.iter();
        rows.filter(|skipped| alone(skipped)).count()
    };
    let tasks = count(|skipped| skipped.task.is_some());
    let secrets = count(|skipped| skipped.repository.is_some());
    let whole = skipped.len().saturating_sub(tasks + secrets);
    // Each workspace of a repository has a row for its one unreadable file,
    // which the reason names.
    let files = skipped.iter();
    let files = files.filter(|skipped| skipped.repository.is_some());
    let files = files.map(|skipped| &skipped.reason);
    let secrets = files.collect::<BTreeSet<_>>().len();
    let words = [
        (whole, "", "workspace", "workspaces"),
        (secrets, "the secrets of ", "repository", "repositories"),
        (tasks, "", "task", "tasks"),
    ];
    let words = words.into_iter().filter(|(count, ..)| *count > 0);
    let words: Vec<String> = words
        .map(|(count, of, one, many)| format!("{of}{}", counted(count, one, many)))
        .collect();
    (whole, and_list(&words))
}
