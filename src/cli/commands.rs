use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "localtable")]
#[command(about = "Self-hosted Airtable-compatible local cache daemon", long_about = None)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Start daemon (HTTP + Unix socket)
    Daemon {
        #[arg(long)]
        port: Option<u16>,
    },
    /// Start HTTP server only
    Serve {
        #[arg(long, default_value = "8899")]
        port: u16,
    },
    /// Check daemon status
    Status,
    /// Stop running daemon
    Stop,
    /// Clear cache
    Clear {
        #[arg(long, default_value = "all")]
        scope: String,
    },
    /// View daemon logs
    Logs {
        #[arg(short, long)]
        follow: bool,
    },
    /// Install as macOS launchd service
    Install {
        /// Persist AIRTABLE_API_KEY into a local secrets file for launchd.
        #[arg(long)]
        write_secrets: bool,
    },
    /// Uninstall macOS launchd service
    Uninstall,
}
