mod commands;
mod maintenance;
mod runtime;
mod service;

use anyhow::Result;
use clap::Parser;
use tracing::{info, Level};

use commands::{Cli, Commands};

pub async fn run() -> Result<()> {
    init_tracing();

    match Cli::parse().command {
        Commands::Daemon { port } => {
            info!("Starting localtable daemon");
            runtime::start_daemon(port).await
        }
        Commands::Serve { port } => {
            info!("Starting HTTP server on port {}", port);
            runtime::start_http_only(port).await
        }
        Commands::Status => maintenance::check_status().await,
        Commands::Stop => maintenance::stop_daemon().await,
        Commands::Clear { scope } => maintenance::clear_cache(&scope).await,
        Commands::Logs { follow } => maintenance::view_logs(follow).await,
        Commands::Install { write_secrets } => service::install_service(write_secrets),
        Commands::Uninstall => service::uninstall_service(),
    }
}

fn init_tracing() {
    let log_level = std::env::var("LOCALTABLE_LOG_LEVEL")
        .or_else(|_| std::env::var("AIRTABLE_LOG_LEVEL"))
        .unwrap_or_else(|_| "info".to_string());
    let level = match log_level.as_str() {
        "trace" => Level::TRACE,
        "debug" => Level::DEBUG,
        "info" => Level::INFO,
        "warn" => Level::WARN,
        "error" => Level::ERROR,
        _ => Level::INFO,
    };

    tracing_subscriber::fmt().with_max_level(level).init();
}
