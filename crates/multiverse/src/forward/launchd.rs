//! What launchd says about the forwarder's jobs, read without root.
//!
//! `launchctl print system/<label>` prints a loaded job, with its program
//! arguments, to any account, and exits with a failure for a job that is
//! not loaded. `launchctl print-disabled system` lists the jobs that are
//! switched off, which is what switching the item off in Login Items does.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{Ran, run_command};

use super::{JOBS, Job};

/// How long one `launchctl` call may take.
const LAUNCHCTL_WAIT: Duration = Duration::from_secs(5);

/// The program that reads launchd's state.
const LAUNCHCTL: &str = "/bin/launchctl";

/// What launchd says about the jobs.
pub trait Launchd: std::fmt::Debug + Send + Sync {
    /// Returns what `launchctl print system/<label>` prints for a loaded
    /// job, or `None` when the job is not loaded or launchd cannot be read.
    fn print(&self, label: &str) -> Option<String>;

    /// Returns what `launchctl print-disabled system` prints, or `None`
    /// when launchd cannot be read.
    fn disabled(&self) -> Option<String>;
}

/// The launchd of this machine, read with `/bin/launchctl`.
#[derive(Debug, Default)]
pub struct SystemLaunchd;

impl Launchd for SystemLaunchd {
    fn print(&self, label: &str) -> Option<String> {
        launchctl(&["print".to_owned(), format!("system/{label}")])
    }

    fn disabled(&self) -> Option<String> {
        launchctl(&["print-disabled".to_owned(), "system".to_owned()])
    }
}

/// A system without launchd, where no job is ever loaded.
#[derive(Debug, Default)]
pub struct NoLaunchd;

impl Launchd for NoLaunchd {
    fn print(&self, _label: &str) -> Option<String> {
        None
    }

    fn disabled(&self) -> Option<String> {
        None
    }
}

/// Runs `launchctl` with `arguments` and returns what it printed when it
/// succeeded.
fn launchctl(arguments: &[String]) -> Option<String> {
    let mut words = vec![LAUNCHCTL.to_owned()];
    words.extend(arguments.iter().cloned());
    match run_command(&words, Path::new("/"), LAUNCHCTL_WAIT, true) {
        Ran::Exited {
            success: true,
            stdout,
        } => Some(String::from_utf8_lossy(&stdout).into_owned()),
        Ran::Exited { .. } | Ran::Unstartable | Ran::TimedOut => None,
    }
}

/// The state of the forwarder's jobs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Forwarder {
    /// No job is loaded or switched off.
    Absent,
    /// A job is switched off, as switching the item off in Login Items
    /// does.
    SwitchedOff,
    /// Some jobs are loaded and others are not.
    PartInstalled {
        /// How many of the four jobs are loaded.
        loaded: usize,
    },
    /// Every job is loaded, and one passes connections to a socket outside
    /// the proxy's state directory.
    OtherSocket {
        /// The socket that the job names.
        socket: PathBuf,
    },
    /// Every job is loaded and passes connections to the sockets in the
    /// proxy's state directory.
    Loaded,
}

impl Forwarder {
    /// Reports whether every job is loaded and names the sockets of the
    /// state directory, which is when Caddy serves the routes on the
    /// sockets alone.
    #[must_use]
    pub fn serves(&self) -> bool {
        *self == Self::Loaded
    }
}

/// Returns the state of the forwarder's jobs that `launchd` reports, for
/// the proxy whose sockets lie in `dir`.
#[must_use]
pub fn forwarder(launchd: &dyn Launchd, dir: &Path) -> Forwarder {
    let printed: Vec<(Job, Option<String>)> = JOBS
        .iter()
        .map(|job| (*job, launchd.print(job.label)))
        .collect();
    let loaded = printed.iter().filter(|(_, text)| text.is_some()).count();
    let disabled = launchd.disabled().unwrap_or_default();
    if JOBS.iter().any(|job| is_disabled(&disabled, job.label)) {
        return Forwarder::SwitchedOff;
    }
    if loaded == 0 {
        return Forwarder::Absent;
    }
    if loaded < JOBS.len() {
        return Forwarder::PartInstalled { loaded };
    }
    for (job, text) in &printed {
        let wanted = job.socket(dir);
        let named = text.as_deref().and_then(socket_argument);
        if named.as_deref() != Some(wanted.as_path()) {
            return Forwarder::OtherSocket {
                socket: named.unwrap_or_default(),
            };
        }
    }
    Forwarder::Loaded
}

/// Reports whether `printed`, the output of `launchctl print-disabled`,
/// lists `label` as disabled.
fn is_disabled(printed: &str, label: &str) -> bool {
    let quoted = format!("\"{label}\"");
    printed.lines().any(|line| {
        let line = line.trim();
        line.strip_prefix(&quoted)
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix("=>"))
            .is_some_and(|state| matches!(state.trim(), "disabled" | "true"))
    })
}

/// Returns the path that follows `--socket` in the `arguments` block of
/// `printed`, the output of `launchctl print` for one job, which lists one
/// argument on each line.
fn socket_argument(printed: &str) -> Option<PathBuf> {
    let mut lines = printed.lines().map(str::trim);
    lines.find(|line| *line == "arguments = {")?;
    let arguments: Vec<&str> = lines.take_while(|line| *line != "}").collect();
    let at = arguments.iter().position(|word| *word == "--socket")?;
    arguments.get(at + 1).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use super::{Forwarder, JOBS, Launchd, forwarder, is_disabled, socket_argument};

    #[derive(Debug, Default)]
    struct Fake {
        printed: BTreeMap<&'static str, String>,
        disabled: String,
    }

    impl Launchd for Fake {
        fn print(&self, label: &str) -> Option<String> {
            self.printed.get(label).cloned()
        }

        fn disabled(&self) -> Option<String> {
            Some(self.disabled.clone())
        }
    }

    fn printed(socket: &Path) -> String {
        format!(
            "system/x = {{\n\tactive count = 0\n\tpath = /Library/LaunchDaemons/x.plist\n\tstate = waiting\n\n\tprogram = /Library/Application Support/mxv/forward/mxv-forward\n\targuments = {{\n\t\t/Library/Application Support/mxv/forward/mxv-forward\n\t\trelay\n\t\t--socket\n\t\t{}\n\t}}\n\n\tinherited environment = {{\n\t}}\n}}\n",
            socket.display()
        )
    }

    fn all_loaded(dir: &Path) -> Fake {
        Fake {
            printed: JOBS
                .iter()
                .map(|job| (job.label, printed(&job.socket(dir))))
                .collect(),
            disabled: String::new(),
        }
    }

    #[test]
    fn four_loaded_jobs_that_name_the_state_directory_serve() {
        let dir = Path::new("/Users/someone/.local/state/mxv/proxy");
        let state = forwarder(&all_loaded(dir), dir);
        assert_eq!(state, Forwarder::Loaded);
        assert!(state.serves());
    }

    #[test]
    fn no_loaded_job_is_absent() {
        let state = forwarder(&Fake::default(), Path::new("/state"));
        assert_eq!(state, Forwarder::Absent);
        assert!(!state.serves());
    }

    #[test]
    fn three_loaded_jobs_are_part_installed() {
        let dir = Path::new("/state");
        let mut fake = all_loaded(dir);
        fake.printed.remove(JOBS[3].label);
        assert_eq!(
            forwarder(&fake, dir),
            Forwarder::PartInstalled { loaded: 3 }
        );
    }

    #[test]
    fn a_switched_off_job_is_reported_before_the_count_of_loaded_jobs() {
        let dir = Path::new("/state");
        let mut fake = all_loaded(dir);
        fake.printed.remove(JOBS[0].label);
        fake.disabled = format!(
            "disabled services = {{\n\t\"com.apple.screensharing\" => enabled\n\t\"{}\" => disabled\n}}\n",
            JOBS[0].label
        );
        assert_eq!(forwarder(&fake, dir), Forwarder::SwitchedOff);
    }

    #[test]
    fn an_enabled_override_is_not_switched_off() {
        let text = format!("\t\"{}\" => enabled\n", JOBS[0].label);
        assert!(!is_disabled(&text, JOBS[0].label));
        assert!(!is_disabled(
            "\t\"dev.crumbkit.mxv.forward-http-v4x\" => disabled\n",
            JOBS[0].label
        ));
    }

    #[test]
    fn jobs_that_name_another_state_directory_report_its_socket() {
        let fake = all_loaded(Path::new("/other"));
        assert_eq!(
            forwarder(&fake, Path::new("/state")),
            Forwarder::OtherSocket {
                socket: PathBuf::from("/other/http.sock")
            }
        );
    }

    #[test]
    fn the_socket_argument_keeps_a_path_with_spaces() {
        let text = printed(Path::new("/Users/some one/state/proxy/http.sock"));
        assert_eq!(
            socket_argument(&text),
            Some(PathBuf::from("/Users/some one/state/proxy/http.sock"))
        );
        assert_eq!(socket_argument("state = waiting\n"), None);
    }
}
