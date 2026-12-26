use std::ops::ControlFlow;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use super::lines::QUEUE_PIECES;
use super::{Ended, Streaming, Watch};
use crate::clock::now;

/// The most bytes that crumbkit-process reads from a pipe at once, and so
/// the largest piece that the queue carries.
const PIECE: usize = 8 * 1024;

#[test]
fn a_stream_whose_sink_blocks_holds_at_most_its_bound() {
    let marker = std::env::temp_dir().join(format!("phase-stream-bound-{}", std::process::id()));
    // The program prints 64 MiB and then creates the marker.
    let script = format!("head -c 67108864 /dev/zero; : > '{}'", marker.display());
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs a shell in place of docker, as stream_with_ticks runs docker"
    )]
    let mut command = Command::new("/bin/sh");
    command.args(["-c", &script]);
    let mut streaming = Streaming::start(command).unwrap();
    let gauge = Arc::clone(&streaming.receiver.as_ref().unwrap().gauge);
    let mut bytes = 0;
    let mut blocked = false;

    // The sink blocks on its first line until a send has waited for room,
    // or, with no bound, until the program has printed everything, and
    // then reads the rest.
    let ended = streaming.pass(Watch::default(), &mut |event| {
        if let Some((_, text)) = event {
            if !blocked {
                blocked = true;
                let started = now();
                while !gauge.waited()
                    && !marker.exists()
                    && started.elapsed() < Duration::from_secs(120)
                {
                    crate::clock::pause(Duration::from_millis(10));
                }
            }
            bytes += text.len();
        }
        ControlFlow::Continue(())
    });
    let ran = streaming.finish(false);

    let _ = std::fs::remove_file(&marker);
    assert_eq!(ended, Ended::Exited);
    assert!(matches!(ran, Ok(Ok(_))), "{ran:?}");
    assert_eq!(bytes, 64 * 1024 * 1024, "the stream lost bytes");
    // Besides the full queue, a copy that waits holds one piece, and the
    // sink counts the piece it has just taken until it returns it.
    let peak = gauge.peak();
    assert!(
        peak <= (QUEUE_PIECES + 2) * PIECE,
        "the queue held {peak} bytes"
    );
}
