use anyhow::Result;
use localtable::config::Config;
use serde::Serialize;
use std::path::Path;

use super::service;

#[derive(Debug, Serialize)]
struct StatusOutput {
    daemon: DaemonStatusOutput,
    paths: PathsOutput,
    service: ServiceStatusOutput,
}

#[derive(Debug, Serialize)]
struct DaemonStatusOutput {
    running: bool,
    pid: Option<u32>,
    http_url: Option<String>,
    socket_path: Option<String>,
}

#[derive(Debug, Serialize)]
struct PathsOutput {
    cache_dir: String,
    config_dir: String,
    log_path: String,
}

#[derive(Debug, Serialize)]
struct ServiceStatusOutput {
    label: Option<String>,
    installed: bool,
    plist_path: Option<String>,
    wrapper_path: Option<String>,
    secrets_path: Option<String>,
}

pub(crate) async fn check_status(json: bool) -> Result<()> {
    let status = collect_status()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        print_human_status(&status);
    }

    Ok(())
}

fn collect_status() -> Result<StatusOutput> {
    let config = Config::load()?;
    let config_dir = Config::resolve_config_dir()?;

    Ok(StatusOutput {
        daemon: collect_daemon_status(&config.cache_dir)?,
        paths: PathsOutput {
            cache_dir: config.cache_dir.display().to_string(),
            config_dir: config_dir.display().to_string(),
            log_path: config.log_path.display().to_string(),
        },
        service: collect_service_status()?,
    })
}

fn collect_daemon_status(cache_dir: &Path) -> Result<DaemonStatusOutput> {
    let pid_file = cache_dir.join("daemon.pid");
    if !pid_file.exists() {
        return Ok(DaemonStatusOutput {
            running: false,
            pid: None,
            http_url: None,
            socket_path: None,
        });
    }

    let pid: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;

    #[cfg(unix)]
    {
        use std::process::Command;

        let output = Command::new("ps").args(["-p", &pid.to_string()]).output()?;
        if !output.status.success() {
            let _ = std::fs::remove_file(&pid_file);
            return Ok(DaemonStatusOutput {
                running: false,
                pid: None,
                http_url: None,
                socket_path: None,
            });
        }
    }

    let http_url = std::fs::read_to_string(cache_dir.join("daemon.port"))
        .ok()
        .map(|port| format!("http://127.0.0.1:{}", port.trim()));
    let socket_path = cache_dir.join("localtable.sock");

    Ok(DaemonStatusOutput {
        running: true,
        pid: Some(pid),
        http_url,
        socket_path: socket_path
            .exists()
            .then(|| socket_path.display().to_string()),
    })
}

fn collect_service_status() -> Result<ServiceStatusOutput> {
    let Some(paths) = service::service_paths()? else {
        return Ok(ServiceStatusOutput {
            label: None,
            installed: false,
            plist_path: None,
            wrapper_path: None,
            secrets_path: None,
        });
    };

    Ok(ServiceStatusOutput {
        label: Some(paths.label.to_string()),
        installed: paths.plist_path.exists(),
        plist_path: Some(paths.plist_path.display().to_string()),
        wrapper_path: Some(paths.wrapper_path.display().to_string()),
        secrets_path: Some(paths.secrets_path.display().to_string()),
    })
}

fn print_human_status(status: &StatusOutput) {
    if let Some(pid) = status.daemon.pid {
        println!("Daemon is running (PID: {})", pid);
        if let Some(http_url) = &status.daemon.http_url {
            println!("HTTP: {}", http_url);
        }
        if let Some(socket_path) = &status.daemon.socket_path {
            println!("Socket: {}", socket_path);
        }
    } else {
        println!("Daemon is not running");
    }

    if let Some(label) = &status.service.label {
        if status.service.installed {
            println!("launchd: installed ({})", label);
            if let Some(plist_path) = &status.service.plist_path {
                println!("Plist: {}", plist_path);
            }
        } else {
            println!("launchd: not installed");
        }
    }
}

pub(crate) async fn stop_daemon() -> Result<()> {
    let cache_dir = Config::resolve_cache_dir()?;
    let pid_file = cache_dir.join("daemon.pid");
    if !pid_file.exists() {
        println!("Daemon is not running");
        return Ok(());
    }

    let pid: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;

    #[cfg(unix)]
    {
        use std::process::Command;
        println!("Stopping daemon (PID: {})...", pid);
        Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .output()?;
        println!("Daemon stopped");
    }

    #[cfg(not(unix))]
    println!("Stop command not implemented for this platform");

    Ok(())
}

pub(crate) async fn clear_cache(scope: &str) -> Result<()> {
    let config = Config::load()?;
    let port = std::fs::read_to_string(config.cache_dir.join("daemon.port"))
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(config.port);
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/_local/cache/clear"))
        .json(&serde_json::json!({ "scope": scope }))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await?
        .error_for_status()?;
    println!("Cache cleared: {scope}");
    Ok(())
}

pub(crate) async fn view_logs(follow: bool) -> Result<()> {
    let config = Config::load()?;
    if !config.log_path.exists() {
        println!("No log file found");
        return Ok(());
    }

    if follow {
        #[cfg(unix)]
        {
            use std::process::Command;
            let log_path = config
                .log_path
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Log path contains non-UTF-8 characters"))?;
            Command::new("tail").args(["-f", log_path]).status()?;
        }

        #[cfg(not(unix))]
        println!("Follow mode not implemented for this platform");
    } else {
        println!("{}", std::fs::read_to_string(&config.log_path)?);
    }

    Ok(())
}
