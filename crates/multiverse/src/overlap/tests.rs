use std::sync::{Condvar, Mutex};
use std::thread::{self, ThreadId};
use std::time::Duration;

use super::{MOST_HELPERS, both, each, each_inside};

/// Counts the reads that have begun.
#[derive(Default)]
struct Begun(Mutex<usize>, Condvar);

impl Begun {
    /// Notes that a read has begun, and waits until `wanted` have. It fails
    /// the test when they have not after 10 seconds.
    fn wait_for(&self, wanted: usize) {
        let mut begun = self.0.lock().unwrap();
        *begun += 1;
        self.1.notify_all();
        let (begun, waited) = self
            .1
            .wait_timeout_while(begun, Duration::from_secs(10), |begun| *begun < wanted)
            .unwrap();
        assert!(!waited.timed_out(), "only {begun} reads began");
    }
}

#[test]
fn two_reads_run_at_the_same_time_and_keep_their_places() {
    let begun = Begun::default();
    let read = |result| {
        begun.wait_for(2);
        result
    };
    assert_eq!(both(|| read(1), || read(2)), (1, 2));
}

#[test]
fn a_read_that_finds_no_free_thread_runs_after_the_other() {
    /// Overlaps `left` more reads, each inside the one before, and returns the
    /// thread of each second read. All the calls are open at the same time, so
    /// each helper thread among them holds its place at the same time.
    fn nested(left: usize) -> Vec<ThreadId> {
        if left == 0 {
            return Vec::new();
        }
        let (mut threads, own) = both(|| nested(left - 1), || thread::current().id());
        threads.push(own);
        threads
    }
    let threads = nested(MOST_HELPERS * 3);
    assert_eq!(threads.len(), MOST_HELPERS * 3, "every read ran");
    let here = thread::current().id();
    let helpers = threads.iter().filter(|thread| **thread != here).count();
    // Another test of the same process can hold a place meanwhile.
    assert!((1..=MOST_HELPERS).contains(&helpers), "{helpers} helpers");
}

#[test]
fn the_first_failure_in_the_order_of_the_items_is_returned() {
    let begun = Begun::default();
    let found: Result<Vec<usize>, usize> = each(&[10, 20, 30], |place, item| {
        begun.wait_for(3);
        if place == 0 { Ok(*item) } else { Err(*item) }
    });
    assert_eq!(found, Err(20));
}

#[test]
fn the_results_have_the_order_of_the_items() {
    let items: Vec<usize> = (0..9).collect();
    let found: Result<Vec<usize>, ()> = each(&items, |place, item| Ok(place * 10 + item));
    assert_eq!(found.unwrap(), [0, 11, 22, 33, 44, 55, 66, 77, 88]);
}

#[test]
fn items_inside_an_overlap_keep_their_order_and_report_the_first_failure() {
    let items: Vec<usize> = (0..9).collect();
    let found: Result<Vec<usize>, ()> = each_inside(&items, &|item| Ok(item * 2));
    assert_eq!(found.unwrap(), [0, 2, 4, 6, 8, 10, 12, 14, 16]);
    let failed = each_inside(&items, &|item| if *item < 4 { Ok(()) } else { Err(*item) });
    assert_eq!(failed, Err(4));
}

#[test]
fn items_inside_overlaps_add_no_thread_beside_the_helpers() {
    let items: Vec<usize> = (0..MOST_HELPERS * 3).collect();
    let now = Mutex::new((0_usize, 0_usize));
    let found: Result<Vec<Vec<()>>, ()> = each_inside(&items, &|_| {
        each_inside(&items, &|_| {
            {
                let mut now = now.lock().unwrap();
                now.0 += 1;
                now.1 = now.1.max(now.0);
            }
            thread::yield_now();
            now.lock().unwrap().0 -= 1;
            Ok(())
        })
    });
    assert_eq!(found.unwrap().len(), items.len());
    let most = now.lock().unwrap().1;
    assert!((1..=MOST_HELPERS + 1).contains(&most), "{most} at once");
}
