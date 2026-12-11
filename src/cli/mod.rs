mod commands;
mod maintenance;
mod runtime;
mod schema;
mod service;

use anyhow::Result;
use clap::Parser;
use tracing::info;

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
        Commands::Status { json } => maintenance::check_status(json).await,
        Commands::Stop => maintenance::stop_daemon().await,
        Commands::Clear { scope } => maintenance::clear_cache(&scope).await,
        Commands::Logs { follow } => maintenance::view_logs(follow).await,
        Commands::Install { write_secrets } => service::install_service(write_secrets),
        Commands::Uninstall => service::uninstall_service(),
        Commands::Schema { command } => schema::run(command).await,
    }
}

fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
}
