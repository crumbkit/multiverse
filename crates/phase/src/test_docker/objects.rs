//! The docker objects of the tests: lists and removes the containers, volumes
//! and networks that carry a label.

use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Output};

/// Runs `docker <args>` and returns what it printed and how it ended, or
/// `None` when there is no `docker` to run.
fn docker(args: &[&str]) -> Option<Output> {
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the test fixture lists and removes objects in a real docker daemon, and a docker that hangs holds up only the test run"
    )]
    Command::new("docker").args(args).output().ok()
}

/// A kind of docker object that phase labels.
#[derive(Clone, Copy, Debug)]
pub(super) enum Kind {
    Container,
    Volume,
    Network,
}

impl Kind {
    /// All kinds, containers first, so a swept container no longer holds a
    /// volume or a network when the sweep reaches them.
    pub(super) const ALL: [Self; 3] = [Self::Container, Self::Volume, Self::Network];

    /// The `docker` command of the kind.
    pub(super) const fn command(self) -> &'static str {
        match self {
            Self::Container => "container",
            Self::Volume => "volume",
            Self::Network => "network",
        }
    }

    /// The arguments that list the id of every object of the kind. A
    /// volume's id is its name.
    fn list(self) -> Vec<&'static str> {
        match self {
            Self::Container => vec!["container", "ls", "--all", "--quiet", "--no-trunc"],
            Self::Volume => vec!["volume", "ls", "--quiet"],
            Self::Network => vec!["network", "ls", "--quiet", "--no-trunc"],
        }
    }

    /// The `docker inspect` template that prints an object's id, its name
    /// and its labels as JSON.
    const fn template(self) -> &'static str {
        match self {
            Self::Container => "{{json .Id}}\t{{json .Name}}\t{{json .Config.Labels}}",
            Self::Volume => "{{json .Name}}\t{{json .Name}}\t{{json .Labels}}",
            Self::Network => "{{json .Id}}\t{{json .Name}}\t{{json .Labels}}",
        }
    }

    /// Asks docker to remove the object `id`, and returns what docker
    /// answered when it did not.
    pub(super) fn remove(self, id: &str) -> Result<(), String> {
        let args: Vec<&str> = match self {
            Self::Container => vec!["rm", "--force", "--volumes", "--", id],
            Self::Volume | Self::Network => vec![self.command(), "rm", "--", id],
        };
        succeeded(docker(&args)).map(|_| ())
    }

    /// Returns the ids of the objects of the kind that docker has now, or
    /// what docker answered when it listed none.
    pub(super) fn ids(self) -> Result<BTreeSet<String>, String> {
        let listed = succeeded(docker(&self.list()))?;
        Ok(listed.split_whitespace().map(str::to_owned).collect())
    }
}

/// Returns the standard output of a docker command that succeeded, and
/// what docker answered on standard error for one that failed.
fn succeeded(output: Option<Output>) -> Result<String, String> {
    let output = output.ok_or("there is no docker to run")?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{}, {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// A docker object and its labels.
pub(super) struct Labelled {
    /// The id by which docker finds the object.
    pub(super) id: String,
    /// The object's name.
    pub(super) name: String,
    /// The object's labels.
    pub(super) labels: BTreeMap<String, String>,
}

/// Returns each object of `kind` that has labels, and none when no docker
/// daemon answers.
pub(super) fn labelled(kind: Kind) -> Vec<Labelled> {
    let Ok(ids) = kind.ids() else {
        return Vec::new();
    };
    if ids.is_empty() {
        return Vec::new();
    }
    let mut args = vec![kind.command(), "inspect", "--format", kind.template(), "--"];
    args.extend(ids.iter().map(String::as_str));
    // Docker fails for an object that went away meanwhile, and still prints
    // the others.
    let Some(output) = docker(&args) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let id: String = serde_json::from_str(fields.next()?).ok()?;
            let name: String = serde_json::from_str(fields.next()?).ok()?;
            let labels: Option<BTreeMap<String, String>> =
                serde_json::from_str(fields.next()?).ok()?;
            Some(Labelled {
                id,
                name: name.trim_start_matches('/').to_owned(),
                labels: labels?,
            })
        })
        .collect()
}

/// Removes each container, volume and network that carries the label
/// `label`, such as `mxv.workspace-id=<id>`, and with each container its
/// anonymous volumes.
pub(crate) fn remove_labelled(label: &str) {
    let filter = format!("label={label}");
    for kind in Kind::ALL {
        let mut args = kind.list();
        args.extend(["--filter", &filter]);
        let Some(listed) = docker(&args) else {
            continue;
        };
        for object in String::from_utf8_lossy(&listed.stdout).split_whitespace() {
            // A drop cannot fail the test. The next sweep finds what is left.
            let _ = kind.remove(object);
        }
    }
}
