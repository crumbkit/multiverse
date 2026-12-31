//! Runs reads that do not depend on each other at the same time.
//!
//! Most of the time of an archive goes into waiting for git, so two reads
//! that overlap take the time of the longer one. The caller proves that the
//! reads are independent: neither writes what the other reads.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::{panic, thread};

use crate::workspaces::together;

#[cfg(test)]
mod tests;

/// How many threads [`both`] adds in the whole process. A call that finds
/// all of them busy runs its two reads one after another, so calls inside
/// calls, for several checkouts at once, start a bounded number of git
/// processes and never wait for a place.
const MOST_HELPERS: usize = 6;

/// How many threads [`both`] may still start.
static FREE: AtomicUsize = AtomicUsize::new(MOST_HELPERS);

/// One of the threads of [`MOST_HELPERS`], given back when it drops.
struct Place;

impl Place {
    /// Takes a place, or returns `None` when all of them are taken.
    fn take() -> Option<Self> {
        FREE.try_update(Ordering::SeqCst, Ordering::SeqCst, |free| {
            free.checked_sub(1)
        })
        .ok()
        .map(|_| Self)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        FREE.fetch_add(1, Ordering::SeqCst);
    }
}

/// What a helper thread takes over from the thread that starts it: nothing
/// outside the tests, and in a test the variables that the test adds to each
/// git command of its thread.
struct Caller {
    /// The variables of the test.
    #[cfg(test)]
    env: Vec<(String, String)>,
}

impl Caller {
    /// Returns what this thread hands on.
    fn here() -> Self {
        Self {
            #[cfg(test)]
            env: crate::git::env_of_this_thread(),
        }
    }

    /// Runs `work` in a helper thread as the caller's thread would.
    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "only a test has something to hand on")
    )]
    fn run<R>(&self, work: impl FnOnce() -> R) -> R {
        #[cfg(test)]
        crate::git::take_env(&self.env);
        work()
    }
}

/// Runs `first` in this thread and `second` in another one at the same time,
/// and returns both results. It runs `second` after `first` when no thread is
/// free. Both run whatever the other returns, so a caller that looks at the
/// results in the order in which the reads would run one after another
/// reports the same failure.
pub(crate) fn both<A, B: Send>(first: impl FnOnce() -> A, second: impl Fn() -> B + Sync) -> (A, B) {
    let Some(_place) = Place::take() else {
        let first = first();
        return (first, second());
    };
    let caller = Caller::here();
    thread::scope(|scope| {
        let helper = thread::Builder::new().spawn_scoped(scope, || caller.run(&second));
        let first = first();
        let second = match helper.map(thread::ScopedJoinHandle::join) {
            Ok(Ok(result)) => result,
            Ok(Err(panicked)) => panic::resume_unwind(panicked),
            // The machine refused to start the thread.
            Err(_) => second(),
        };
        (first, second)
    })
}

/// Runs `read` with each of `items` and its place, up to four at the same
/// time, and returns the results in the order of `items`. When several fail,
/// it returns the failure of the first one in that order, and it starts no
/// item after one that failed.
pub(crate) fn each<T: Sync, R: Send, E: Send>(
    items: &[T],
    read: impl Fn(usize, &T) -> Result<R, E> + Sync,
) -> Result<Vec<R>, E> {
    let alone: Vec<Vec<usize>> = (0..items.len()).map(|place| vec![place]).collect();
    let caller = Caller::here();
    let results = together(
        items.len(),
        &alone,
        |place| {
            let item = items.get(place)?;
            Some(caller.run(|| read(place, item)))
        },
        |result| matches!(result, Some(Err(_))),
    );
    // Only an item after a failure has no result, so the failure comes first.
    results.into_iter().flatten().flatten().collect()
}

/// Runs `read` with each of `items`, as many at the same time as [`both`]
/// finds free threads for, and returns the results in the order of `items`.
/// When several fail, it returns the failure of the first one in that order.
/// Unlike [`each`], it adds no threads beside those of [`both`], so it can run
/// inside another overlap, at any depth.
pub(crate) fn each_inside<T: Sync, R: Send, E: Send>(
    items: &[T],
    read: &(impl Fn(&T) -> Result<R, E> + Sync),
) -> Result<Vec<R>, E> {
    if items.len() < 2 {
        return items.iter().map(read).collect();
    }
    // This thread keeps the larger part and splits it at once, so the items get
    // the free threads before the overlaps inside the first item do.
    let (first, second) = items.split_at(items.len().div_ceil(2));
    let (first, second) = both(|| each_inside(first, read), || each_inside(second, read));
    let mut results = first?;
    results.extend(second?);
    Ok(results)
}
