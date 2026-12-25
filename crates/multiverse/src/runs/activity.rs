//! Records when an mxv command last named a workspace.

use std::fs;
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use super::Runs;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::store;

/// The file in a workspace's run directory whose modification time is when
/// an mxv command last named the workspace. Its name starts with `.`, so it
/// is never read as a run record.
const TOUCHED_FILE: &str = ".touched";

/// The keeper that [`Runs::keep_touched`] starts, which touches a
/// workspace until it is dropped. It holds no thread when its thread could
/// not start.
#[derive(Debug)]
pub struct Toucher(Option<Touching>);

/// The thread of a [`Toucher`], and the sender whose drop stops it.
#[derive(Debug)]
struct Touching {
    /// Dropping it tells the thread to stop.
    stop: mpsc::Sender<()>,
    /// The thread that touches the workspace.
    thread: std::thread::JoinHandle<()>,
}

impl Drop for Toucher {
    fn drop(&mut self) {
        if let Some(Touching { stop, thread }) = self.0.take() {
            drop(stop);
            let _ = thread.join();
        }
    }
}

impl Runs {
    /// Records that an mxv command named the workspace `name` now, as the
    /// modification time of the file `<runs>/<name>/.touched`.
    /// [`Runs::touched`] reads it back.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the file cannot be written.
    pub fn touch(&self, name: &WorkspaceName) -> Result<(), Error> {
        store::touch_file(&self.workspace_dir(name).join(TOUCHED_FILE))
    }

    /// Touches the workspace `name` now and again every `every` until the
    /// returned [`Toucher`] is dropped, for a command that runs as long as
    /// a person uses it, such as `mxv exec` or `mxv logs --follow`. A touch
    /// that cannot be written is skipped, as for [`Runs::touch`].
    #[must_use]
    pub fn keep_touched(&self, name: &WorkspaceName, every: Duration) -> Toucher {
        let _ = self.touch(name);
        let (stop, stopped) = mpsc::channel::<()>();
        let runs = self.clone();
        let name = name.clone();
        // A keeper that cannot start leaves the workspace touched once, at
        // the start of the command.
        let thread = std::thread::Builder::new()
            .name("mxv-touch".to_owned())
            .spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                    let _ = runs.touch(&name);
                }
            })
            .ok();
        Toucher(thread.map(|thread| Touching { stop, thread }))
    }

    /// Returns when an mxv command last named the workspace `name`, as
    /// [`Runs::touch`] recorded it, or `None` when none has since the
    /// workspace's run files were deleted.
    #[must_use]
    pub fn touched(&self, name: &WorkspaceName) -> Option<SystemTime> {
        fs::metadata(self.workspace_dir(name).join(TOUCHED_FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
    }
}
