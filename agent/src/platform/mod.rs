//! OS abstraction. Features are cross-platform; each OS supplies its own implementation and
//! reports what it supports through [`caps`] so the UI can hide what isn't available.
pub mod service;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use serde::Serialize;

/// Prevent console windows from flashing when a Windows service spawns helpers.
pub fn hide_console(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let _ = cmd;
}

pub fn hide_console_std(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd;
}

#[derive(Serialize, Clone, Debug)]
pub struct Caps {
    pub os: &'static str,
    /// Running as a background service separate from the user's desktop session.
    pub service_mode: bool,
    pub desktop: bool,
    pub desktop_sessions: bool,
    pub bring_to_console: bool,
    pub secure_attention: bool,
    pub audio: bool,
    pub blank_screen: bool,
    pub block_input: bool,
    pub match_resolution: bool,
    pub clipboard_files: bool,
    pub virtual_display: bool,
    pub run_as_system: bool,
    pub run_as_elevated: bool,
    pub services: bool,
    pub startup_apps: bool,
    pub recycle_bin: bool,
    pub webrtc: bool,
    pub hw_encoders: Vec<String>,
}

pub fn caps() -> Caps {
    let webrtc = cfg!(feature = "webrtc");
    #[cfg(windows)]
    {
        return Caps {
            os: "windows",
            service_mode: windows::is_service_context(),
            desktop: true,
            desktop_sessions: true,
            bring_to_console: true,
            secure_attention: true,
            audio: true,
            blank_screen: true,
            block_input: true,
            match_resolution: true,
            clipboard_files: true,
            virtual_display: true,
            run_as_system: true,
            run_as_elevated: true,
            services: true,
            startup_apps: true,
            recycle_bin: true,
            webrtc,
            hw_encoders: crate::desktop::encode::hw_encoder_names(),
        };
    }
    #[cfg(target_os = "linux")]
    {
        let x11 = linux::x11_available() || crate::desktop::fake_desktop();
        return Caps {
            os: "linux",
            service_mode: nix::unistd::geteuid().is_root(),
            desktop: x11,
            desktop_sessions: true,
            bring_to_console: false,
            secure_attention: x11,
            audio: true,
            blank_screen: x11,
            block_input: x11,
            match_resolution: x11,
            clipboard_files: x11,
            virtual_display: true,
            run_as_system: nix::unistd::geteuid().is_root(),
            run_as_elevated: false,
            services: std::path::Path::new("/run/systemd/system").exists(),
            startup_apps: true,
            recycle_bin: true,
            webrtc,
            hw_encoders: vec![],
        };
    }
    #[cfg(target_os = "macos")]
    {
        return Caps {
            os: "macos",
            service_mode: false,
            desktop: true,
            desktop_sessions: false,
            bring_to_console: false,
            secure_attention: false,
            audio: false,
            blank_screen: false,
            block_input: false,
            match_resolution: false,
            clipboard_files: false,
            virtual_display: false,
            run_as_system: false,
            run_as_elevated: false,
            services: true,
            startup_apps: true,
            recycle_bin: true,
            webrtc,
            hw_encoders: vec![],
        };
    }
    #[allow(unreachable_code)]
    Caps {
        os: "other",
        service_mode: false,
        desktop: false,
        desktop_sessions: false,
        bring_to_console: false,
        secure_attention: false,
        audio: false,
        blank_screen: false,
        block_input: false,
        match_resolution: false,
        clipboard_files: false,
        virtual_display: false,
        run_as_system: false,
        run_as_elevated: false,
        services: false,
        startup_apps: false,
        recycle_bin: false,
        webrtc,
        hw_encoders: vec![],
    }
}

/// Power and session actions. `lock` and `monitor_off` act on the interactive session.
pub async fn power(action: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        return windows::power(action).await;
    }
    #[cfg(target_os = "linux")]
    {
        return linux::power(action).await;
    }
    #[cfg(target_os = "macos")]
    {
        return macos::power(action).await;
    }
    #[allow(unreachable_code)]
    {
        anyhow::bail!("power action {action} not supported on this OS")
    }
}

/// How a launched program should run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RunAs {
    /// The logged-in user of the interactive session (default).
    #[default]
    User,
    /// The user with an elevated (admin) token, where the OS has such a thing.
    Elevated,
    /// The service account (SYSTEM on Windows, root on Linux).
    System,
}

/// Open a file, folder, URL or program visibly on the user's desktop.
pub fn launch_visible(target: &str, args: &[String]) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        return windows::launch_in_session(target, args, true);
    }
    #[cfg(target_os = "linux")]
    {
        return linux::launch_visible(target, args);
    }
    #[allow(unreachable_code)]
    {
        if args.is_empty() {
            open::that_detached(target)?;
        } else {
            let mut c = std::process::Command::new(target);
            c.args(args);
            c.spawn()?;
        }
        Ok(())
    }
}

/// Build a command that runs as `who`. On Windows from a service this goes through
/// `CreateProcessAsUser`, which is handled by [`spawn_captured`] instead.
pub fn base_command(program: &str, args: &[String], run_as: RunAs) -> anyhow::Result<tokio::process::Command> {
    let mut c = tokio::process::Command::new(program);
    c.args(args);
    hide_console(&mut c);
    #[cfg(target_os = "linux")]
    linux::apply_run_as(&mut c, run_as)?;
    #[cfg(not(target_os = "linux"))]
    let _ = run_as;
    Ok(c)
}

/// A spawned child with piped stdout/stderr, independent of how it was created.
pub struct Captured {
    pub stdout: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    pub stderr: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    pub wait: std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<i32>> + Send>>,
    pub kill: Box<dyn FnOnce() + Send>,
}

/// Spawn a program with captured output as the requested account. Environment entries are
/// added on top of the account's environment.
pub fn spawn_captured(program: &str, args: &[String], run_as: RunAs, env: &[(String, String)], cwd: Option<&str>) -> anyhow::Result<Captured> {
    #[cfg(windows)]
    {
        if windows::is_service_context() && run_as != RunAs::System {
            return windows::spawn_captured_as_user(program, args, run_as == RunAs::Elevated, env, cwd);
        }
    }
    let mut c = base_command(program, args, run_as)?;
    c.envs(env.iter().cloned());
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = c.spawn()?;
    let stdout = Box::new(child.stdout.take().unwrap());
    let stderr = Box::new(child.stderr.take().unwrap());
    let pid = child.id();
    Ok(Captured {
        stdout,
        stderr,
        wait: Box::pin(async move { Ok(child.wait().await?.code().unwrap_or(-1)) }),
        kill: Box::new(move || {
            if let Some(pid) = pid {
                crate::sysmon::kill_tree(pid);
            }
        }),
    })
}

/// Name of the user logged in at the interactive session, if any.
pub fn interactive_user() -> Option<String> {
    #[cfg(windows)]
    {
        return windows::active_session_user();
    }
    #[cfg(target_os = "linux")]
    {
        return linux::graphical_user().map(|u| u.name);
    }
    #[allow(unreachable_code)]
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).ok()
}

/// Home directory of the interactive user (falls back to the service account's).
pub fn interactive_home() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        if windows::is_service_context() {
            if let Some(u) = windows::active_session_user() {
                let p = std::path::PathBuf::from(format!(r"C:\Users\{u}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if nix::unistd::geteuid().is_root() {
            if let Some(u) = linux::graphical_user() {
                return Some(u.home);
            }
        }
    }
    dirs::home_dir()
}

/// Environment needed to reach the graphical session (DISPLAY/XAUTHORITY on Linux).
pub fn linux_display_env() -> Vec<(String, String)> {
    #[cfg(target_os = "linux")]
    {
        return linux::display_env();
    }
    #[allow(unreachable_code)]
    vec![]
}

/// Show a notification to whoever is at the PC.
pub fn notify(title: &str, body: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        return windows::notify(title, body);
    }
    #[cfg(target_os = "linux")]
    {
        let mut c = std::process::Command::new("notify-send");
        c.args(["--app-name=LService", title, body]);
        for (k, v) in linux::display_env() {
            c.env(k, v);
        }
        if linux::is_root() {
            if let Some(u) = linux::graphical_user() {
                use std::os::unix::process::CommandExt;
                c.uid(u.uid).gid(u.gid).env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path=/run/user/{}/bus", u.uid));
            }
        }
        let o = c.output().map_err(|e| anyhow::anyhow!("notify-send: {e}"))?;
        if !o.status.success() {
            anyhow::bail!("notify-send: {}", String::from_utf8_lossy(&o.stderr).trim());
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", esc(body), esc(title));
        std::process::Command::new("osascript").args(["-e", &script]).status()?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    {
        let _ = (title, body);
        anyhow::bail!("notifications are not supported on this OS")
    }
}
