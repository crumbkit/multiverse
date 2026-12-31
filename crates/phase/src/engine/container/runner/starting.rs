//! The start of one app's containers, which goes on each time `up` asks.
//!
//! [`ComposeStart`] prepares the app once, then launches its processes one
//! after another, each once the one before it is ready. Between two calls
//! it holds the wait for the container that is not ready yet, so `up` can
//! launch other apps and look at all the waiting containers in turn.

use std::cell::OnceCell;
use std::path::PathBuf;
use std::time::Duration;

use crate::engine::container::app;
use crate::engine::container::command::{check, check_compose};
use crate::engine::container::names::Scope;
use crate::engine::container::objects::{self, Inspected, ensure_image};
use crate::engine::container::runner::clean_up::clean_up;
use crate::engine::container::runner::ready::{Readiness, Waiting};
use crate::engine::container::runner::volumes::unchecked_owners;
use crate::engine::container::runner::{ComposeRunner, Halt, halt, left};
use crate::engine::container::secrets::ImageConfig;
use crate::engine::containers::{
    Advanced, Before, ContainerStart, ContainersStart, ContainersStarted,
};
use crate::error::PhaseError;
use crate::record::run::VolumeOwner;
use crate::source::Source;

/// What every process of an app's start uses, settled before the first
/// one is launched.
pub(super) struct Prepared {
    /// The empty project directory of the compose project.
    pub(super) dir: PathBuf,
    /// The names of the references that no child inherits.
    pub(super) cleared: Vec<String>,
    /// The image's configuration, when a process receives secret files.
    pub(super) image_config: Option<ImageConfig>,
    /// The owner that the app wants for its volumes, if any.
    pub(super) wanted_owner: Option<VolumeOwner>,
}

/// The start of one app's containers in progress.
pub(super) struct ComposeStart<'a> {
    /// The runner.
    pub(super) runner: &'a ComposeRunner,
    /// What to start.
    pub(super) start: ContainerStart<'a>,
    /// The scope of the app.
    pub(super) scope: Scope,
    /// What the processes share, once the start has settled it.
    prepared: Option<Prepared>,
    /// How many processes the start has reached.
    reached: usize,
    /// The wait for the container that is not ready yet, and the container
    /// as Docker had it when it started.
    waiting: Option<(Waiting<'a>, Inspected)>,
}

impl<'a> ComposeStart<'a> {
    /// Returns the start of `start` through `runner`, which has done
    /// nothing yet.
    pub(super) fn new(runner: &'a ComposeRunner, start: ContainerStart<'a>) -> Self {
        Self {
            runner,
            scope: runner.scope(&start.workspace, &start.app.name),
            start,
            prepared: None,
            reached: 0,
            waiting: None,
        }
    }

    /// Checks that docker answers, pulls the image, creates the volumes and
    /// checks those of the processes that keep running. An app of which `up`
    /// starts no process needs only the volumes, and gets `None`.
    fn prepare(
        &self,
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
        started: &mut ContainersStarted,
    ) -> Result<Option<Prepared>, Halt> {
        let (runner, start, scope) = (self.runner, &self.start, &self.scope);
        let app = start.app;
        if start.processes.is_empty() {
            let checked = runner.check_docker().and_then(|()| {
                let wanted = runner.ensure_volumes(start, scope, None, started)?;
                runner.check_running_volumes(start, scope, wanted.as_ref(), before, started)
            });
            return unchecked_owners(checked, started).map(|()| None);
        }
        runner.check_docker()?;
        runner.check_compose()?;
        let cleared = app::references(app);
        let dir = runner.project_dir()?;
        // The image is pulled before any container is removed, so a pull
        // that fails leaves the old containers running.
        let mut image_config = None;
        if let Source::Image { image } = &app.source {
            ensure_image(image, left(start.build), start.cancel).map_err(|error| halt(&error))?;
            let has_files = app
                .processes
                .iter()
                .any(|process| app::file_secrets(app, process).next().is_some());
            if has_files {
                image_config =
                    Some(objects::image_config(image.as_str()).map_err(|error| halt(&error))?);
            }
        }
        // The file is checked before any volume is created. Each process's
        // child reads its own form of it, made once its environment is
        // resolved.
        app::compose_file(scope, app, image_config.as_ref())?;
        let wanted_owner = runner.ensure_volumes(start, scope, image_config.as_ref(), started)?;
        let checked =
            runner.check_running_volumes(start, scope, wanted_owner.as_ref(), before, started);
        unchecked_owners(checked, started)?;
        Ok(Some(Prepared {
            dir,
            cleared,
            image_config,
            wanted_owner,
        }))
    }

    /// Goes on with the start as [`ContainersStart::advance`] says, and
    /// returns what ended it early.
    fn go_on(
        &mut self,
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
        started: &mut ContainersStarted,
    ) -> Result<Advanced, Halt> {
        let prepared = match self.prepared.take() {
            Some(prepared) => prepared,
            None => match self.prepare(before, started)? {
                Some(prepared) => prepared,
                None => return Ok(Advanced::Ended),
            },
        };
        let app = self.start.app;
        loop {
            if let Some((waiting, container)) = &mut self.waiting {
                let name = waiting.name();
                match waiting.look(self.start.cancel) {
                    None => {
                        waiting.tell(self.runner.wait_notice.as_ref());
                        self.prepared = Some(prepared);
                        return Ok(Advanced::Waits);
                    }
                    Some(Readiness::Ready) => {
                        started.ready(name, container.restarts, &container.started);
                        self.waiting = None;
                    }
                    Some(Readiness::Cancelled) => return Err(Halt::Cancelled),
                    Some(Readiness::Uncertain) => {
                        started.uncertain = Some(name.clone());
                        return Ok(Advanced::Ended);
                    }
                    Some(Readiness::Failed(problem)) => {
                        started.problem = Some((name.clone(), problem));
                        return Ok(Advanced::Ended);
                    }
                }
            }
            let Some(name) = self.start.processes.get(self.reached) else {
                return Ok(Advanced::Ended);
            };
            if self.start.cancel.is_cancelled() {
                return Err(Halt::Cancelled);
            }
            let process = app.processes.iter().find(|process| &process.name == name);
            self.reached += 1;
            let Some(process) = process else {
                continue;
            };
            self.waiting = self.launch(&prepared, process, before, started)?;
            if self.waiting.is_none() {
                return Ok(Advanced::Ended);
            }
        }
    }
}

impl ContainersStart for ComposeStart<'_> {
    fn advance(
        &mut self,
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
        started: &mut ContainersStarted,
    ) -> Advanced {
        match self.go_on(before, started) {
            Ok(advanced) => advanced,
            Err(Halt::Cancelled) => Advanced::Ended,
            Err(Halt::Failed(error)) => {
                started.removed = clean_up(&self.scope, self.start.app, started);
                started.failure = Some(error);
                Advanced::Ended
            }
        }
    }

    fn unreached(&self) -> usize {
        self.start.processes.len().saturating_sub(self.reached)
    }

    fn put_off(&mut self, time: Duration) {
        if let Some((waiting, _)) = &mut self.waiting {
            waiting.put_off(time);
        }
    }
}

impl ComposeRunner {
    /// Checks that docker's daemon answers, unless it has answered this
    /// runner.
    fn check_docker(&self) -> Result<(), Halt> {
        once(&self.docker_answered, || {
            check().map_err(|error| halt(&error))
        })
    }

    /// Checks that docker has its `compose` plugin, unless this runner has
    /// seen it.
    fn check_compose(&self) -> Result<(), Halt> {
        once(&self.compose_answered, || {
            check_compose().map_err(|error| halt(&error))
        })
    }
}

/// Runs `check` unless `passed` says that it passed before, and remembers
/// a pass.
fn once<E>(passed: &OnceCell<()>, check: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
    if passed.get().is_none() {
        check()?;
        // The cell is empty, so setting it cannot fail.
        let _ = passed.set(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, OnceCell};

    use super::once;

    #[test]
    fn a_check_runs_again_after_a_failure_and_never_after_a_pass() {
        let passed = OnceCell::new();
        let runs = Cell::new(0);
        let check = |answer: Result<(), ()>| {
            once(&passed, || {
                runs.set(runs.get() + 1);
                answer
            })
        };

        assert_eq!(check(Err(())), Err(()));
        assert_eq!(check(Ok(())), Ok(()));
        assert_eq!(check(Err(())), Ok(()));
        assert_eq!(runs.get(), 2);
    }
}
