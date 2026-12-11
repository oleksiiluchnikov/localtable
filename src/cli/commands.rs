use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "localtable")]
#[command(about = "Local cache with an Airtable adapter", long_about = None)]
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
    Status {
        #[arg(long)]
        json: bool,
    },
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
    /// Schema discovery commands
    Schema {
        #[command(subcommand)]
        command: SchemaCommands,
    },
}

#[derive(Subcommand)]
pub(crate) enum SchemaCommands {
    /// Summarize tables and fields in one Airtable base
    Summary {
        /// Airtable base ID (for example `appXXXXXXXXXXXXXX`)
        base_id: String,
        /// Optional TOML schema annotations
        #[arg(long)]
        annotations: Option<PathBuf>,
        /// Emit machine-readable JSON instead of compact text
        #[arg(long)]
        json: bool,
    },
    /// Show field classifications for one Airtable table
    Table {
        /// Airtable base ID (for example `appXXXXXXXXXXXXXX`)
        base_id: String,
        /// Airtable table ID (for example `tblXXXXXXXXXXXXXX`)
        table_id: String,
        /// Optional TOML schema annotations
        #[arg(long)]
        annotations: Option<PathBuf>,
        /// Emit machine-readable JSON instead of compact text
        #[arg(long)]
        json: bool,
    },
    /// Show a directed table graph for one Airtable base
    Graph {
        /// Airtable base ID (for example `appXXXXXXXXXXXXXX`)
        base_id: String,
        /// Optional TOML schema annotations
        #[arg(long)]
        annotations: Option<PathBuf>,
        /// Emit machine-readable JSON instead of compact text
        #[arg(long)]
        json: bool,
    },
    /// Explain one Airtable field without dumping the full schema
    ExplainField {
        /// Airtable base ID (for example `appXXXXXXXXXXXXXX`)
        base_id: String,
        /// Airtable table ID (for example `tblXXXXXXXXXXXXXX`)
        table_id: String,
        /// Airtable field ID (for example `fldXXXXXXXXXXXXXX`)
        field_id: String,
        /// Optional TOML schema annotations
        #[arg(long)]
        annotations: Option<PathBuf>,
        /// Emit machine-readable JSON instead of compact text
        #[arg(long)]
        json: bool,
    },
    /// Explain one directed relationship path between two tables
    Path {
        /// Airtable base ID (for example `appXXXXXXXXXXXXXX`)
        base_id: String,
        /// Starting Airtable table ID
        from_table_id: String,
        /// Target Airtable table ID
        to_table_id: String,
        /// Optional TOML schema annotations
        #[arg(long)]
        annotations: Option<PathBuf>,
        /// Emit machine-readable JSON instead of compact text
        #[arg(long)]
        json: bool,
    },
}
