//! `lservice service install|uninstall|start|stop|status` for each OS.
//!
//! - Windows: a LocalSystem service ("LService") started automatically, with restart-on-failure.
//!   Install also enables software Ctrl+Alt+Del (SoftwareSASGeneration) for the SAS button.
//! - Linux: a systemd unit. As root it is a system unit (can reach every X session and run
//!   commands as root); otherwise a user unit that inherits the desktop session's DISPLAY.
//! - macOS: a LaunchAgent in the user's session.
use crate::ServiceCmd;
use std::path::PathBuf;

pub const NAME: &str = "LService";

pub fn handle(cmd: ServiceCmd, data_dir: PathBuf) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        return super::windows::service_cmd(cmd, data_dir);
    }
    #[cfg(target_os = "linux")]
    {
        return linux(cmd, data_dir);
    }
    #[cfg(target_os = "macos")]
    {
        return macos(cmd, data_dir);
    }
    #[allow(unreachable_code)]
    {
        let _ = (cmd, data_dir);
        anyhow::bail!("service management is not supported on this OS")
    }
}

#[cfg(target_os = "linux")]
fn linux(cmd: ServiceCmd, data_dir: PathBuf) -> anyhow::Result<()> {
    use std::process::Command;
    let root = nix::unistd::geteuid().is_root();
    let unit_path = if root {
        PathBuf::from("/etc/systemd/system/lservice.service")
    } else {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from("~/.config")).join("systemd/user/lservice.service")
    };
    let ctl = |args: &[&str]| -> anyhow::Result<()> {
        let mut c = Command::new("systemctl");
        if !root {
            c.arg("--user");
        }
        let st = c.args(args).status()?;
        if !st.success() {
            anyhow::bail!("systemctl {} failed", args.join(" "));
        }
        Ok(())
    };
    match cmd {
        ServiceCmd::Install => {
            let exe = std::env::current_exe()?;
            let unit = format!(
                "[Unit]\nDescription=LService remote access\nAfter=network-online.target{after}\n\n[Service]\nExecStart={exe} --data-dir {data} run\nRestart=always\nRestartSec=2\n{env}\n[Install]\nWantedBy={wanted}\n",
                exe = exe.display(),
                data = data_dir.display(),
                after = if root { " tailscaled.service" } else { "" },
                env = if root { "" } else { "Environment=RUST_LOG=info\n" },
                wanted = if root { "multi-user.target" } else { "graphical-session.target default.target" },
            );
            std::fs::create_dir_all(unit_path.parent().unwrap())?;
            std::fs::write(&unit_path, unit)?;
            if !root {
                // Make DISPLAY/XAUTHORITY of the current desktop session visible to user units.
                let _ = Command::new("systemctl").args(["--user", "import-environment", "DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY"]).status();
            }
            ctl(&["daemon-reload"])?;
            ctl(&["enable", "--now", "lservice.service"])?;
            println!("Installed {}", unit_path.display());
            print_next_steps(&data_dir);
            Ok(())
        }
        ServiceCmd::Uninstall => {
            let _ = ctl(&["disable", "--now", "lservice.service"]);
            let _ = std::fs::remove_file(&unit_path);
            ctl(&["daemon-reload"])?;
            println!("Removed {}", unit_path.display());
            Ok(())
        }
        ServiceCmd::Start => ctl(&["start", "lservice.service"]),
        ServiceCmd::Stop => ctl(&["stop", "lservice.service"]),
        ServiceCmd::Status => ctl(&["status", "--no-pager", "lservice.service"]),
        ServiceCmd::WinMain => anyhow::bail!("win-main is Windows only"),
    }
}

#[cfg(target_os = "macos")]
fn macos(cmd: ServiceCmd, data_dir: PathBuf) -> anyhow::Result<()> {
    use std::process::Command;
    let plist = dirs::home_dir().unwrap().join("Library/LaunchAgents/com.lservice.agent.plist");
    match cmd {
        ServiceCmd::Install => {
            let exe = std::env::current_exe()?;
            let body = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>com.lservice.agent</string>
<key>ProgramArguments</key><array><string>{}</string><string>--data-dir</string><string>{}</string><string>run</string></array>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
<key>StandardErrorPath</key><string>{}/logs/launchd.log</string>
</dict></plist>"#,
                exe.display(),
                data_dir.display(),
                data_dir.display()
            );
            std::fs::create_dir_all(plist.parent().unwrap())?;
            std::fs::create_dir_all(data_dir.join("logs"))?;
            std::fs::write(&plist, body)?;
            Command::new("launchctl").args(["load", "-w"]).arg(&plist).status()?;
            println!("Installed {}. Grant Screen Recording and Accessibility permissions to lservice in System Settings → Privacy & Security.", plist.display());
            print_next_steps(&data_dir);
            Ok(())
        }
        ServiceCmd::Uninstall => {
            let _ = Command::new("launchctl").args(["unload", "-w"]).arg(&plist).status();
            let _ = std::fs::remove_file(&plist);
            Ok(())
        }
        ServiceCmd::Start => {
            Command::new("launchctl").args(["start", "com.lservice.agent"]).status()?;
            Ok(())
        }
        ServiceCmd::Stop => {
            Command::new("launchctl").args(["stop", "com.lservice.agent"]).status()?;
            Ok(())
        }
        ServiceCmd::Status => {
            Command::new("launchctl").args(["list", "com.lservice.agent"]).status()?;
            Ok(())
        }
        ServiceCmd::WinMain => anyhow::bail!("win-main is Windows only"),
    }
}

#[allow(dead_code)]
pub fn print_next_steps(data_dir: &std::path::Path) {
    println!();
    println!("Next steps:");
    println!("  1. Expose it on your tailnet with HTTPS:  tailscale serve --bg --https=443 http://127.0.0.1:7820");
    println!("  2. Open https://<this-pc>.<tailnet>.ts.net on your phone or laptop and enter the claim code:");
    if let Ok(code) = std::fs::read_to_string(data_dir.join("claim-code.txt")) {
        println!("       {}", code.trim());
    } else {
        println!("       (run `lservice claim-code` once the service has started)");
    }
    println!("  3. Install it as an app from the browser menu (Add to Home Screen / Install).");
}
