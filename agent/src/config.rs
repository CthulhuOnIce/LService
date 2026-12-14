//! `config.toml`: everything the owner can change from Settings.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Address the HTTP server binds to. Loopback by default: `tailscale serve`
    /// terminates HTTPS and proxies to it.
    pub bind: String,
    pub port: u16,
    /// Display name used in the UI, the PWA manifest and the tab title.
    pub pc_name: String,
    /// Accent colour (CSS hex) for the UI and PWA icon.
    pub accent: String,
    /// Badge glyph drawn on the PWA icon (1–2 characters), empty = initials of pc_name.
    pub icon_badge: String,
    /// Open the PWA straight into Remote Desktop.
    pub open_desktop_on_launch: bool,
    pub tailscale: TailscaleConfig,
    pub desktop: DesktopConfig,
    pub terminal: TerminalConfig,
    pub tls: TlsConfig,
    pub updates: UpdateConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TailscaleConfig {
    /// Log in automatically when the request carries the owner's tailnet identity.
    pub auto_login: bool,
    /// How to treat `Tailscale-User-Login` headers on loopback connections:
    /// "verify" (only when the connecting process is tailscaled), "trust", or "ignore".
    pub identity_headers: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopConfig {
    /// auto | crisp | smooth | low
    pub preset: String,
    /// auto | h264 | h265 | av1 | jpeg
    pub codec: String,
    /// auto | ws | webrtc
    pub transport: String,
    pub privacy_indicator: bool,
    pub audio: bool,
    pub clipboard: String, // auto | manual | off
    pub cursor_follows_switch: bool,
    pub edge_switch: bool,
    pub max_fps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    /// Kill detached terminal sessions after this many minutes (0 = never).
    pub idle_timeout_min: u64,
    pub scrollback_bytes: usize,
    pub default_profile: String,
    pub custom_profiles: Vec<CustomProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CustomProfile {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TlsConfig {
    /// PEM certificate and key for direct-bind HTTPS (non-Tailscale-serve setups).
    pub cert: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub check: bool,
    pub repo: String,
    /// GitHub-compatible API base: `https://api.github.com`, or e.g. `https://git.example.com/api/v1`
    /// for a Gitea/Forgejo mirror. Releases come from `{api}/repos/{repo}/releases/latest`.
    pub api: String,
    /// minisign public key used to verify release assets.
    pub pubkey: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".into(),
            port: 7820,
            pc_name: hostname::get().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|_| "My PC".into()),
            accent: "#5b7cfa".into(),
            icon_badge: String::new(),
            open_desktop_on_launch: true,
            tailscale: TailscaleConfig::default(),
            desktop: DesktopConfig::default(),
            terminal: TerminalConfig::default(),
            tls: TlsConfig::default(),
            updates: UpdateConfig::default(),
        }
    }
}
impl Default for TailscaleConfig {
    fn default() -> Self {
        Self { auto_login: true, identity_headers: "verify".into() }
    }
}
impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            preset: "auto".into(),
            codec: "auto".into(),
            transport: "auto".into(),
            privacy_indicator: true,
            audio: true,
            clipboard: "auto".into(),
            cursor_follows_switch: true,
            edge_switch: true,
            max_fps: 60,
        }
    }
}
impl Default for TerminalConfig {
    fn default() -> Self {
        Self { idle_timeout_min: 24 * 60, scrollback_bytes: 2 * 1024 * 1024, default_profile: String::new(), custom_profiles: vec![] }
    }
}
impl Default for UpdateConfig {
    fn default() -> Self {
        Self { check: true, repo: "CthulhuOnIce/LService".into(), api: "https://api.github.com".into(), pubkey: String::new() }
    }
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            let c = Config::default();
            c.save(path)?;
            return Ok(c);
        }
        let s = std::fs::read_to_string(path)?;
        Ok(toml::from_str(&s)?)
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let s = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
    pub fn badge(&self) -> String {
        if !self.icon_badge.trim().is_empty() {
            return self.icon_badge.trim().chars().take(2).collect();
        }
        let words: Vec<&str> = self.pc_name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let s: String = match words.len() {
            0 => "PC".into(),
            1 => words[0].chars().take(2).collect(),
            _ => words.iter().take(2).filter_map(|w| w.chars().next()).collect(),
        };
        s.to_uppercase()
    }
}
