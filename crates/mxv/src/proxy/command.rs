//! The words of `mxv proxy` and `mxv proxy forward`, which clap parses.

use clap::Subcommand;

/// The commands for the proxy that serves the routes of workspaces.
#[derive(Debug, Subcommand)]
pub(crate) enum ProxyCommand {
    /// Show whether the proxy runs, and each route that a workspace declares.
    Status,
    /// Start the proxy, and load the routes of every workspace.
    Start,
    /// Stop the proxy; the next `mxv up` of a workspace with routes starts it again.
    Stop,
    /// Ask a person to trust the proxy's certificate authority, so browsers accept its certificates.
    Trust,
    /// Start the proxy and ask a person to trust its authority; safe to run again.
    Install,
    /// Say what the proxy still needs; it changes nothing.
    Check,
    /// Serve the routes' names without a port on a Mac.
    Forward {
        /// What to do with the forwarder.
        #[command(subcommand)]
        command: ForwardCommand,
    },
}

/// The commands for the forwarder, which passes ports 80 and 443 to the proxy on a Mac.
#[derive(Debug, Subcommand)]
pub(crate) enum ForwardCommand {
    /// Install the forwarder, or bring it up to date; a person types the password for sudo.
    Install,
    /// Remove the forwarder; a person types the password for sudo.
    Remove,
}
