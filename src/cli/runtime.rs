use anyhow::Result;
use std::sync::Arc;
use tracing::{info, warn};

use localtable::{
    config::Config,
    server::{http_server, unix_server, AppState},
};

pub(crate) async fn start_daemon(port_override: Option<u16>) -> Result<()> {
    let config = Config::load()?;
    let port = port_override.unwrap_or(config.port);
    let pid_file = config.cache_dir.join("daemon.pid");
    let port_file = config.cache_dir.join("daemon.port");
    let socket_path = config.socket_path.clone();

    std::fs::write(&pid_file, std::process::id().to_string())?;
    std::fs::write(&port_file, port.to_string())?;

    info!("Daemon PID: {}", std::process::id());
    info!("Socket: {}", socket_path.display());
    info!("HTTP port: {}", port);

    let state = Arc::new(AppState::new(config.clone())?);
    let (shutdown_tx, _) = tokio::sync::broadcast::channel::<()>(1);

    let http_state = state.clone();
    let http_config = config.clone();
    let mut http_shutdown = shutdown_tx.subscribe();
    let http_handle = tokio::spawn(async move {
        tokio::select! {
            result = http_server::start_with_state(http_config, http_state, port) => {
                if let Err(error) = result {
                    tracing::error!("HTTP server error: {}", error);
                }
            }
            _ = http_shutdown.recv() => {
                tracing::debug!("HTTP server received shutdown signal");
            }
        }
    });

    let unix_state = state.clone();
    let unix_config = config.clone();
    let mut unix_shutdown = shutdown_tx.subscribe();
    let mut unix_handle = tokio::spawn(async move {
        tokio::select! {
            result = unix_server::start_with_state(unix_config, unix_state) => {
                if let Err(error) = result {
                    tracing::error!("Unix socket server error: {}", error);
                }
            }
            _ = unix_shutdown.recv() => {
                tracing::debug!("Unix server received shutdown signal");
            }
        }
    });

    tokio::select! {
        _ = http_handle => warn!("HTTP server exited — Unix socket server continues"),
        _ = &mut unix_handle => {
            warn!("Unix socket server exited — shutting down");
            let _ = shutdown_tx.send(());
        }
        _ = tokio::signal::ctrl_c() => {
            info!("Received shutdown signal");
            let _ = shutdown_tx.send(());
        }
    }

    if !unix_handle.is_finished() {
        tokio::select! {
            _ = &mut unix_handle => warn!("Unix socket server exited"),
            _ = tokio::signal::ctrl_c() => {
                info!("Received shutdown signal");
                let _ = shutdown_tx.send(());
            }
        }
    }

    let _ = std::fs::remove_file(&pid_file);
    let _ = std::fs::remove_file(&port_file);
    let _ = std::fs::remove_file(&socket_path);

    Ok(())
}

pub(crate) async fn start_http_only(port: u16) -> Result<()> {
    let config = Config::load()?;
    let state = Arc::new(AppState::new(config.clone())?);

    let http_handle = tokio::spawn(async move {
        if let Err(error) = http_server::start_with_state(config, state, port).await {
            tracing::error!("HTTP server error: {}", error);
        }
    });

    tokio::select! {
        _ = http_handle => warn!("HTTP server exited"),
        _ = tokio::signal::ctrl_c() => info!("Received shutdown signal"),
    }

    Ok(())
}
