use anyhow::Result;
use localtable::config::Config;
use tracing::warn;

pub(crate) async fn check_status() -> Result<()> {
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
        let output = Command::new("ps").args(["-p", &pid.to_string()]).output()?;
        if output.status.success() {
            println!("Daemon is running (PID: {})", pid);
            let port_file = cache_dir.join("daemon.port");
            if let Ok(port) = std::fs::read_to_string(&port_file) {
                println!("HTTP: http://127.0.0.1:{}", port.trim());
            }
            let socket = cache_dir.join("localtable.sock");
            if socket.exists() {
                println!("Socket: {}", socket.display());
            }
        } else {
            println!("Daemon is not running (stale PID file)");
            let _ = std::fs::remove_file(&pid_file);
        }
    }

    #[cfg(not(unix))]
    println!("Status check not implemented for this platform");

    Ok(())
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
    println!("Clearing cache: {}", scope);

    let port_file = config.cache_dir.join("daemon.port");
    let pid_file = config.cache_dir.join("daemon.pid");
    if port_file.exists() && pid_file.exists() {
        if let Ok(port_str) = std::fs::read_to_string(&port_file) {
            if let Ok(port) = port_str.trim().parse::<u16>() {
                let response = reqwest::Client::new()
                    .post(format!("http://127.0.0.1:{}/clear", port))
                    .header("Content-Type", "application/json")
                    .body(serde_json::json!({ "scope": scope }).to_string())
                    .timeout(std::time::Duration::from_secs(5))
                    .send()
                    .await;
                match response {
                    Ok(response) if response.status().is_success() => {
                        println!("Cache cleared via daemon (L1 + L2)");
                        return Ok(());
                    }
                    Ok(response) => warn!(
                        "Daemon /clear returned {}, falling back to filesystem delete",
                        response.status()
                    ),
                    Err(error) => warn!(
                        "Daemon /clear request failed ({}), falling back to filesystem delete",
                        error
                    ),
                }
            }
        }
    }

    if scope == "all" {
        let bases_dir = config.cache_dir.join("bases");
        if bases_dir.exists() {
            std::fs::remove_dir_all(&bases_dir)?;
            std::fs::create_dir_all(&bases_dir)?;
        }
        println!("All L2 cache files cleared");
    } else if let Some(base_id) = scope.strip_prefix("base:") {
        let base_dir = config.cache_dir.join("bases").join(base_id);
        if base_dir.exists() {
            std::fs::remove_dir_all(&base_dir)?;
        }
        println!("L2 cache cleared for base: {}", base_id);
    } else if let Some(rest) = scope.strip_prefix("table:") {
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() == 2 {
            let table_file = config
                .cache_dir
                .join("bases")
                .join(parts[0])
                .join("tables")
                .join(format!("{}.mpack", parts[1]));
            if table_file.exists() {
                std::fs::remove_file(&table_file)?;
            }
            println!("L2 cache cleared for table: {}:{}", parts[0], parts[1]);
        }
    }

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
