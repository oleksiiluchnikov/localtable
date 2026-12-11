use anyhow::Result;
#[cfg(target_os = "macos")]
use localtable::config::Config;
#[cfg(any(target_os = "macos", test))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub(crate) const SERVICE_LABEL: &str = "dev.localtable.daemon";

#[derive(Debug, Clone)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct ServicePaths {
    pub(crate) label: &'static str,
    pub(crate) plist_path: PathBuf,
    pub(crate) wrapper_path: PathBuf,
    pub(crate) secrets_path: PathBuf,
}

pub(crate) fn service_paths() -> Result<Option<ServicePaths>> {
    #[cfg(target_os = "macos")]
    {
        let home_dir =
            dirs::home_dir().ok_or_else(|| anyhow::anyhow!("Could not find home directory"))?;
        let config_dir = Config::resolve_config_dir()?;

        Ok(Some(ServicePaths {
            label: SERVICE_LABEL,
            plist_path: home_dir
                .join("Library/LaunchAgents")
                .join(format!("{}.plist", SERVICE_LABEL)),
            wrapper_path: config_dir.join("launch-daemon.sh"),
            secrets_path: config_dir.join("secrets"),
        }))
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(None)
    }
}

#[cfg(target_os = "macos")]
fn write_private_file(path: &Path, content: &str, mode: u32) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(mode)
        .open(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    file.write_all(content.as_bytes())?;
    Ok(())
}

pub(crate) fn install_service(
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] write_secrets: bool,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;

        let Some(paths) = service_paths()? else {
            anyhow::bail!("Service path resolution should succeed on macOS")
        };
        let binary_path = std::env::current_exe()?;
        let plist_dir = paths
            .plist_path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Could not determine LaunchAgents directory"))?;
        std::fs::create_dir_all(plist_dir)?;

        let config_dir = Config::resolve_config_dir()?;
        std::fs::create_dir_all(&config_dir)?;
        std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o700))?;
        let log_path = config_dir.join("daemon.log");

        let api_key = std::env::var("AIRTABLE_API_KEY").ok();
        if write_secrets {
            if let Some(key) = &api_key {
                write_private_file(
                    &paths.secrets_path,
                    &format!("AIRTABLE_API_KEY={}\n", key),
                    0o600,
                )?;
                println!("Credentials written to: {}", paths.secrets_path.display());
            } else {
                println!("WARNING: --write-secrets was set but AIRTABLE_API_KEY is not in the environment.");
            }
        }

        let wrapper_content = wrapper_script_content(&paths.secrets_path, &binary_path);
        write_private_file(&paths.wrapper_path, &wrapper_content, 0o700)?;

        let plist_content = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{wrapper}</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>RUST_LOG</key>
        <string>info</string>
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>"#,
            label = paths.label,
            wrapper = paths.wrapper_path.display(),
            log = log_path.display(),
        );
        std::fs::write(&paths.plist_path, plist_content)?;

        let plist_str = paths
            .plist_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Plist path contains non-UTF-8 characters"))?;
        let output = std::process::Command::new("launchctl")
            .args(["load", "-w", plist_str])
            .output()?;

        if output.status.success() {
            println!("Service installed and started");
            println!("Plist:   {}", paths.plist_path.display());
            println!("Wrapper: {}", paths.wrapper_path.display());
            println!("Binary:  {}", binary_path.display());
            if write_secrets {
                println!("Secrets: {}", paths.secrets_path.display());
            } else {
                println!();
                println!("No credentials were persisted during install.");
                println!("Run `localtable install --write-secrets` if you want launchd to source AIRTABLE_API_KEY from a local secrets file.");
            }
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            anyhow::bail!("Failed to load service: {}", stderr);
        }
    }

    #[cfg(not(target_os = "macos"))]
    println!("Service installation is only supported on macOS");

    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn wrapper_script_content(secrets_path: &Path, binary_path: &Path) -> String {
    format!(
        "#!/bin/sh\n# Auto-generated by localtable install — do not edit manually.\n# Export variables from the local secrets file so launchd child processes inherit them.\nif [ -f \"{secrets}\" ]; then\n    set -a\n    . \"{secrets}\"\n    set +a\nfi\nexec \"{binary}\" daemon\n",
        secrets = secrets_path.display(),
        binary = binary_path.display(),
    )
}

pub(crate) fn uninstall_service() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let Some(paths) = service_paths()? else {
            anyhow::bail!("Service path resolution should succeed on macOS")
        };
        if paths.plist_path.exists() {
            let plist_str = paths
                .plist_path
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Plist path contains non-UTF-8 characters"))?;
            let _ = std::process::Command::new("launchctl")
                .args(["unload", plist_str])
                .output();

            std::fs::remove_file(&paths.plist_path)?;
            println!("Service uninstalled");

            if paths.wrapper_path.exists() {
                let _ = std::fs::remove_file(&paths.wrapper_path);
                println!("Removed wrapper: {}", paths.wrapper_path.display());
            }
        } else {
            println!("Service is not installed");
        }
    }

    #[cfg(not(target_os = "macos"))]
    println!("Service uninstallation is only supported on macOS");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::wrapper_script_content;
    use std::path::Path;

    #[test]
    fn wrapper_exports_sourced_secret_assignments() {
        let script =
            wrapper_script_content(Path::new("/tmp/secrets"), Path::new("/tmp/localtable"));

        assert!(script.contains("set -a"));
        assert!(script.contains(". \"/tmp/secrets\""));
        assert!(script.contains("exec \"/tmp/localtable\" daemon"));
    }
}
