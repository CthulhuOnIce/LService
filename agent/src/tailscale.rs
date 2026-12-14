//! Tailscale integration: identity of the connecting peer, status, and `tailscale serve` setup.
//!
//! Identity comes from two places:
//! - `Tailscale-User-Login` headers added by `tailscale serve` when it proxies to our loopback
//!   port. Any local process could forge such a header, so by default ("verify") we only trust it
//!   when the TCP peer of the loopback connection is owned by the tailscaled process.
//! - Direct connections from a tailnet address (100.64.0.0/10 or fd7a:115c:a1e0::/48), resolved
//!   with `tailscale whois`.
use axum::http::HeaderMap;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub fn is_tailnet_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..128).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

pub fn cli_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for p in [r"C:\Program Files\Tailscale\tailscale.exe", r"C:\Program Files (x86)\Tailscale\tailscale.exe"] {
            if std::path::Path::new(p).exists() {
                return Some(p.into());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in ["/Applications/Tailscale.app/Contents/MacOS/Tailscale", "/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale"] {
            if std::path::Path::new(p).exists() {
                return Some(p.into());
            }
        }
    }
    let name = if cfg!(windows) { "tailscale.exe" } else { "tailscale" };
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(name)).find(|p| p.exists()))
}

async fn run_cli(args: &[&str]) -> anyhow::Result<String> {
    let cli = cli_path().ok_or_else(|| anyhow::anyhow!("tailscale CLI not found"))?;
    let mut cmd = tokio::process::Command::new(cli);
    cmd.args(args).kill_on_drop(true);
    crate::platform::hide_console(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(8), cmd.output()).await??;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub struct Tailscale {
    whois_cache: Mutex<HashMap<IpAddr, (Instant, Option<String>)>>,
}

impl Default for Tailscale {
    fn default() -> Self {
        Self { whois_cache: Mutex::new(HashMap::new()) }
    }
}

impl Tailscale {
    /// Login name of the tailnet user behind this request, if it can be established safely.
    pub async fn identity(&self, mode: &str, headers: &HeaderMap, peer: SocketAddr, local_port: u16) -> Option<String> {
        if peer.ip().is_loopback() {
            if mode == "ignore" {
                return None;
            }
            let login = headers.get("tailscale-user-login")?.to_str().ok()?.to_string();
            if login.is_empty() {
                return None;
            }
            if mode == "trust" {
                return Some(login);
            }
            let name = tokio::task::spawn_blocking(move || peer_process_name(peer, local_port)).await.ok().flatten();
            match name {
                Some(n) if n.to_lowercase().contains("tailscale") => Some(login),
                other => {
                    tracing::warn!("ignoring Tailscale identity header from non-tailscaled process {:?}", other);
                    None
                }
            }
        } else if is_tailnet_ip(&peer.ip()) {
            self.whois(peer.ip()).await
        } else {
            None
        }
    }

    async fn whois(&self, ip: IpAddr) -> Option<String> {
        if let Some((t, v)) = self.whois_cache.lock().get(&ip) {
            if t.elapsed() < Duration::from_secs(60) {
                return v.clone();
            }
        }
        let res = run_cli(&["whois", "--json", &ip.to_string()]).await.ok().and_then(|s| {
            let v: Value = serde_json::from_str(&s).ok()?;
            // Tagged devices have no human login; treat them as anonymous.
            v.pointer("/UserProfile/LoginName").and_then(|l| l.as_str()).filter(|l| !l.contains("tagged-devices")).map(String::from)
        });
        self.whois_cache.lock().insert(ip, (Instant::now(), res.clone()));
        res
    }

    pub async fn status(&self) -> Value {
        let Some(_) = cli_path() else {
            return serde_json::json!({ "installed": false });
        };
        let status = run_cli(&["status", "--json"]).await.ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        let serve = run_cli(&["serve", "status", "--json"]).await.ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
        let dns = status.as_ref().and_then(|s| s.pointer("/Self/DNSName")).and_then(|v| v.as_str()).map(|s| s.trim_end_matches('.').to_string());
        serde_json::json!({
            "installed": true,
            "backend_state": status.as_ref().and_then(|s| s.get("BackendState")).cloned(),
            "dns_name": dns,
            "url": dns.as_ref().map(|d| format!("https://{d}")),
            "ips": status.as_ref().and_then(|s| s.pointer("/Self/TailscaleIPs")).cloned(),
            "user": status.as_ref().and_then(|s| {
                let uid = s.pointer("/Self/UserID")?.as_i64()?;
                s.pointer(&format!("/User/{uid}/LoginName")).cloned()
            }),
            "serve": serve,
        })
    }

    /// `tailscale serve --bg --https=443 http://127.0.0.1:<port>`
    pub async fn enable_serve(&self, port: u16) -> anyhow::Result<String> {
        run_cli(&["serve", "--bg", "--yes", "--https=443", &format!("http://127.0.0.1:{port}")]).await
    }
    pub async fn disable_serve(&self) -> anyhow::Result<String> {
        run_cli(&["serve", "--https=443", "off"]).await
    }
}

/// Name of the process owning the client side of a loopback TCP connection to `local_port`.
pub fn peer_process_name(peer: SocketAddr, local_port: u16) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        return linux_peer_process(peer, local_port);
    }
    #[cfg(windows)]
    {
        return crate::platform::windows::tcp_owner_name(peer, local_port);
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("lsof")
            .args(["-nP", &format!("-iTCP@{}:{}", peer.ip(), peer.port()), "-sTCP:ESTABLISHED", "-Fpc"])
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout);
        let mut pid_ok = false;
        for line in s.lines() {
            if let Some(p) = line.strip_prefix('p') {
                pid_ok = p.parse::<u32>().ok() != Some(std::process::id());
            } else if let Some(c) = line.strip_prefix('c') {
                if pid_ok {
                    return Some(c.to_string());
                }
            }
        }
        let _ = local_port;
        return None;
    }
    #[allow(unreachable_code)]
    {
        let _ = (peer, local_port);
        None
    }
}

#[cfg(target_os = "linux")]
fn linux_peer_process(peer: SocketAddr, local_port: u16) -> Option<String> {
    // Find the socket inode whose local address is the peer and remote port is ours.
    let files = if peer.is_ipv4() { ["/proc/net/tcp"] } else { ["/proc/net/tcp6"] };
    let mut inode = None;
    for f in files {
        let s = std::fs::read_to_string(f).ok()?;
        for line in s.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            let lport = cols[1].rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok());
            let rport = cols[2].rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok());
            if lport == Some(peer.port()) && rport == Some(local_port) {
                inode = Some(cols[9].to_string());
                break;
            }
        }
    }
    let target = format!("socket:[{}]", inode?);
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let pid = entry.file_name();
        if !pid.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else { continue };
        for fd in fds.flatten() {
            if std::fs::read_link(fd.path()).map(|l| l.to_string_lossy() == target).unwrap_or(false) {
                return std::fs::read_to_string(entry.path().join("comm")).ok().map(|s| s.trim().to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tailnet_ranges() {
        assert!(is_tailnet_ip(&"100.101.102.103".parse().unwrap()));
        assert!(!is_tailnet_ip(&"100.128.0.1".parse().unwrap()));
        assert!(!is_tailnet_ip(&"192.168.1.2".parse().unwrap()));
        assert!(is_tailnet_ip(&"fd7a:115c:a1e0::1".parse().unwrap()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_own_process_for_loopback_peer() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (_s, peer) = l.accept().unwrap();
        let name = peer_process_name(peer, port);
        assert!(name.is_some(), "should find this test process");
        drop(c);
    }
}
