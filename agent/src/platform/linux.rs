//! Linux specifics: graphical session discovery (X11), power actions, running as the desktop user.
use super::RunAs;
use std::path::PathBuf;

#[derive(Clone, Debug, serde::Serialize)]
pub struct GraphicalUser {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct XSession {
    /// Stable id for the picker: the display name (":0").
    pub id: String,
    pub display: String,
    pub xauthority: Option<String>,
    pub user: Option<String>,
    pub active: bool,
    pub kind: String,
}

pub fn is_root() -> bool {
    nix::unistd::geteuid().is_root()
}

pub fn user_by_name(name: &str) -> Option<GraphicalUser> {
    let u = nix::unistd::User::from_name(name).ok()??;
    Some(GraphicalUser { name: u.name, uid: u.uid.as_raw(), gid: u.gid.as_raw(), home: u.dir })
}

pub fn user_by_uid(uid: u32) -> Option<GraphicalUser> {
    let u = nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(uid)).ok()??;
    Some(GraphicalUser { name: u.name, uid: u.uid.as_raw(), gid: u.gid.as_raw(), home: u.dir })
}

fn proc_env(pid: &str) -> Vec<(String, String)> {
    std::fs::read(format!("/proc/{pid}/environ"))
        .map(|b| {
            b.split(|c| *c == 0)
                .filter_map(|kv| {
                    let s = String::from_utf8_lossy(kv);
                    s.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn proc_uid(pid: &str) -> Option<u32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    s.lines().find(|l| l.starts_with("Uid:"))?.split_whitespace().nth(1)?.parse().ok()
}

/// All X displays on this machine with the credentials needed to connect to them.
pub fn x_sessions() -> Vec<XSession> {
    let mut out: Vec<XSession> = vec![];
    let current = std::env::var("DISPLAY").ok();
    // Our own session first (non-root development or user service).
    if let Some(d) = current.clone() {
        out.push(XSession {
            id: d.clone(),
            display: d,
            xauthority: std::env::var("XAUTHORITY").ok(),
            user: std::env::var("USER").ok(),
            active: true,
            kind: "x11".into(),
        });
    }
    // Discover other displays from sockets + processes that use them.
    let sockets: Vec<String> = std::fs::read_dir("/tmp/.X11-unix")
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_prefix('X').map(|n| format!(":{n}"))).collect())
        .unwrap_or_default();
    let can_scan = is_root();
    for disp in sockets {
        if out.iter().any(|s| norm_display(&s.display) == norm_display(&disp)) {
            continue;
        }
        let mut sess = XSession { id: disp.clone(), display: disp.clone(), xauthority: None, user: None, active: false, kind: "x11".into() };
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let pid = e.file_name().to_string_lossy().to_string();
                if !pid.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if !can_scan && proc_uid(&pid) != Some(nix::unistd::getuid().as_raw()) {
                    continue;
                }
                let env = proc_env(&pid);
                if env.iter().any(|(k, v)| k == "DISPLAY" && norm_display(v) == norm_display(&disp)) {
                    sess.xauthority = env.iter().find(|(k, _)| k == "XAUTHORITY").map(|(_, v)| v.clone());
                    sess.user = proc_uid(&pid).and_then(user_by_uid).map(|u| u.name);
                    if sess.xauthority.is_none() {
                        if let Some(u) = sess.user.as_deref().and_then(user_by_name) {
                            let p = u.home.join(".Xauthority");
                            if p.exists() {
                                sess.xauthority = Some(p.to_string_lossy().to_string());
                            }
                        }
                    }
                    break;
                }
            }
        }
        out.push(sess);
    }
    // Mark the loginctl-active session.
    if let Ok(o) = std::process::Command::new("loginctl").args(["list-sessions", "--no-legend"]).output() {
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let id = line.split_whitespace().next().unwrap_or("");
            if id.is_empty() {
                continue;
            }
            if let Ok(o) = std::process::Command::new("loginctl").args(["show-session", id, "-p", "Display", "-p", "Active", "-p", "Type"]).output() {
                let s = String::from_utf8_lossy(&o.stdout);
                let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
                if get("Active") == "yes" && !get("Display").is_empty() {
                    let d = get("Display");
                    for x in out.iter_mut() {
                        if norm_display(&x.display) == norm_display(&d) {
                            x.active = true;
                        }
                    }
                }
                if get("Type") == "wayland" && get("Active") == "yes" {
                    out.push(XSession { id: format!("wayland-{id}"), display: String::new(), xauthority: None, user: None, active: true, kind: "wayland".into() });
                }
            }
        }
    }
    out
}

fn norm_display(d: &str) -> String {
    let d = d.trim();
    let d = d.strip_prefix("unix").unwrap_or(d);
    d.split('.').next().unwrap_or(d).to_string()
}

pub fn x11_available() -> bool {
    x_sessions().iter().any(|s| s.kind == "x11")
}

/// The user that owns the active graphical session.
pub fn graphical_user() -> Option<GraphicalUser> {
    if !is_root() {
        return user_by_uid(nix::unistd::getuid().as_raw());
    }
    let s = x_sessions();
    let pick = s.iter().find(|x| x.active && x.user.is_some()).or_else(|| s.iter().find(|x| x.user.is_some()))?;
    user_by_name(pick.user.as_deref()?)
}

/// The DISPLAY/XAUTHORITY of the active graphical session, for spawning GUI programs.
pub fn display_env() -> Vec<(String, String)> {
    let s = x_sessions();
    let Some(pick) = s.iter().find(|x| x.active && x.kind == "x11").or_else(|| s.iter().find(|x| x.kind == "x11")) else {
        return vec![];
    };
    let mut v = vec![("DISPLAY".to_string(), pick.display.clone())];
    if let Some(x) = &pick.xauthority {
        v.push(("XAUTHORITY".into(), x.clone()));
    }
    v
}

pub fn apply_run_as(c: &mut tokio::process::Command, run_as: RunAs) -> anyhow::Result<()> {
    match run_as {
        RunAs::System => {
            if !is_root() {
                anyhow::bail!("LService is not running as root, so it cannot run commands as root");
            }
        }
        RunAs::Elevated => anyhow::bail!("'elevated' is a Windows concept; use 'system' to run as root"),
        RunAs::User => {
            if is_root() {
                if let Some(u) = graphical_user() {
                    c.uid(u.uid).gid(u.gid);
                    c.env("HOME", &u.home).env("USER", &u.name).env("LOGNAME", &u.name);
                    c.env("XDG_RUNTIME_DIR", format!("/run/user/{}", u.uid));
                }
            }
            for (k, v) in display_env() {
                c.env(k, v);
            }
        }
    }
    Ok(())
}

pub fn launch_visible(target: &str, args: &[String]) -> anyhow::Result<()> {
    let mut c = if args.is_empty() && (target.contains("://") || std::path::Path::new(target).exists() && !is_executable(target)) {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(target);
        c
    } else {
        let mut c = std::process::Command::new(target);
        c.args(args);
        c
    };
    for (k, v) in display_env() {
        c.env(k, v);
    }
    if is_root() {
        if let Some(u) = graphical_user() {
            use std::os::unix::process::CommandExt;
            c.uid(u.uid).gid(u.gid).env("HOME", &u.home).env("USER", &u.name);
            c.env("XDG_RUNTIME_DIR", format!("/run/user/{}", u.uid));
            c.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path=/run/user/{}/bus", u.uid));
        }
    }
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c.spawn()?;
    Ok(())
}

fn is_executable(p: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

async fn sh(args: &[&str]) -> anyhow::Result<()> {
    let mut c = tokio::process::Command::new(args[0]);
    c.args(&args[1..]);
    for (k, v) in display_env() {
        c.env(k, v);
    }
    let o = c.output().await?;
    if !o.status.success() {
        anyhow::bail!("{} failed: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

pub async fn power(action: &str) -> anyhow::Result<()> {
    match action {
        "lock" => sh(&["loginctl", "lock-sessions"]).await,
        "sleep" => sh(&["systemctl", "suspend"]).await,
        "hibernate" => sh(&["systemctl", "hibernate"]).await,
        "restart" => sh(&["systemctl", "reboot"]).await,
        "shutdown" => sh(&["systemctl", "poweroff"]).await,
        "logoff" => {
            let u = graphical_user().ok_or_else(|| anyhow::anyhow!("no graphical user"))?;
            sh(&["loginctl", "terminate-user", &u.name]).await
        }
        "monitor_off" => sh(&["xset", "dpms", "force", "off"]).await,
        other => anyhow::bail!("unknown power action {other}"),
    }
}
