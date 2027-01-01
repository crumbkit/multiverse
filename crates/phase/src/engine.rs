//! The engine that starts, supervises and stops an app's processes.
//!
//! The `run` module carries out `up`, `down` and `restart`. It reaches host
//! processes only through the `host` module's `HostRunner`, so a test
//! supplies a fake of it.

pub(crate) mod exec;
pub mod host;
pub mod keeper;
pub(crate) mod probe;
pub(crate) mod restart;
pub(crate) mod run;
pub(crate) mod wait_notice;
