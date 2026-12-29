//! Runs a limited number of reads at the same time.
//!
//! A read is work that changes nothing that another read of the same call
//! depends on, such as `git status` in one checkout. Work that archives or
//! deletes stays with its caller, one at a time.

use std::sync::{Mutex, PoisonError};
use std::{panic, thread};

#[cfg(test)]
pub(crate) mod tests;

/// Runs `read` with each of `items` and returns the results in the order of
/// `items`. The reads start in that order, and up to `most` of them run at the
/// same time, one of them in this thread, which also takes the share of each
/// thread that the machine refuses to start.
///
/// `read` owns its item, so it can return the item beside what it found. A
/// read that panics panics here once the running threads have ended, so the
/// caller never gets a list that lacks a result.
pub(crate) fn together<T: Send, R: Send>(
    items: Vec<T>,
    most: usize,
    read: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let helpers = items.len().min(most).saturating_sub(1);
    let queue = Mutex::new(items.into_iter().enumerate());
    // A thread holds the lock only while it takes an item.
    let next = || queue.lock().unwrap_or_else(PoisonError::into_inner).next();
    let worker = || {
        let mut done = Vec::new();
        while let Some((place, item)) = next() {
            done.push((place, read(item)));
        }
        done
    };
    let mut done = thread::scope(|scope| {
        let helpers: Vec<_> = (0..helpers)
            .filter_map(|_| thread::Builder::new().spawn_scoped(scope, worker).ok())
            .collect();
        let mut done = worker();
        for helper in helpers {
            match helper.join() {
                Ok(more) => done.extend(more),
                Err(panicked) => panic::resume_unwind(panicked),
            }
        }
        done
    });
    done.sort_by_key(|(place, _)| *place);
    done.into_iter().map(|(_, result)| result).collect()
}
