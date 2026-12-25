//! Whether something inside a container answers on a port that docker
//! publishes on the host. It connects to the port and runs no docker command.

use std::io::{self, Read as _};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use crate::cancel::Cancel;
use crate::clock::now;
use crate::net;

/// How long a readiness probe waits for a published port to close a
/// connection, which tells a port that nothing inside the container
/// listens on from one that something does.
const PROBE_WAIT: Duration = Duration::from_millis(300);

/// Reports whether something inside a container answers on the host port
/// `port` within `timeout`. Docker's port proxy accepts a connection to a
/// published port before anything in the container listens, and then closes
/// it at once, so the probe counts the port as answering only when a
/// connection stays open for 300 ms or the container sends data. The connection gets
/// at most 300 ms, and must then stay open for the full 300 ms or bring
/// data, so a `timeout` too short to leave 300 ms after the connection
/// gives no answer. [`crate::plan::probe::LEAST_PUBLISHED_PROBE_TIMEOUT`]
/// is the shortest timeout that the plan allows for this check. It reports
/// no answer once `cancel` is set.
pub(crate) fn answers_within(port: u16, timeout: Duration, cancel: &Cancel) -> bool {
    let began = now();
    let connect = PROBE_WAIT.min(timeout.saturating_sub(PROBE_WAIT));
    if connect.is_zero() {
        return false;
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = net::connect_timeout(&address, connect) else {
        return false;
    };
    if timeout.saturating_sub(began.elapsed()) < PROBE_WAIT {
        return false;
    }
    let hold = PROBE_WAIT;
    let held = now();
    let mut byte = [0_u8; 1];
    loop {
        if cancel.is_cancelled() {
            return false;
        }
        let left = hold.saturating_sub(held.elapsed());
        if left.is_zero() {
            return true;
        }
        if stream
            .set_read_timeout(Some(left.min(ANSWER_POLL)))
            .is_err()
        {
            return false;
        }
        match stream.read(&mut byte) {
            Ok(read) => return read > 0,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return false,
        }
    }
}

/// The longest that [`answers_within`] reads before it checks its cancel
/// flag again.
const ANSWER_POLL: Duration = Duration::from_millis(50);
