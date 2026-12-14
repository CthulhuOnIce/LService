//! Self-update from GitHub releases. Release assets are verified with minisign before the
//! running binary is replaced. The service manager (SCM recovery, systemd Restart=always,
//! launchd KeepAlive) restarts the process.
use crate::config::UpdateConfig;
use crate::state::Shared;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::time::Duration;

/// Compile-time default public key, set by the release workflow.
const BUILTIN_PUBKEY: Option<&str> = option_env!("LSERVICE_UPDATE_PUBKEY");

#[derive(Serialize, Clone, Debug)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub newer: bool,
    pub notes: String,
    pub url: String,
    #[serde(skip)]
    asset: Option<String>,
    #[serde(skip)]
    sig: Option<String>,
}

pub fn asset_name() -> String {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = std::env::consts::ARCH;
    format!("lservice-{os}-{arch}{}", if cfg!(windows) { ".exe" } else { "" })
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().user_agent(concat!("lservice/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(120)).build()?)
}

pub async fn check(cfg: &UpdateConfig) -> Result<UpdateInfo> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", cfg.repo);
    let v: serde_json::Value = client()?.get(&url).send().await?.error_for_status()?.json().await?;
    let tag = v["tag_name"].as_str().ok_or_else(|| anyhow!("no releases"))?.trim_start_matches('v').to_string();
    let cur = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
    let newer = semver::Version::parse(&tag).map(|l| l > cur).unwrap_or(false);
    let name = asset_name();
    let find = |n: &str| {
        v["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"] == n)).and_then(|x| x["browser_download_url"].as_str()).map(String::from)
    };
    Ok(UpdateInfo {
        current: cur.to_string(),
        latest: tag,
        newer,
        notes: v["body"].as_str().unwrap_or("").chars().take(4000).collect(),
        url: v["html_url"].as_str().unwrap_or("").into(),
        asset: find(&name),
        sig: find(&format!("{name}.minisig")),
    })
}

pub fn verify(pubkey: &str, data: &[u8], sig: &str) -> Result<()> {
    let pk = minisign_verify::PublicKey::from_base64(pubkey.trim()).map_err(|e| anyhow!("bad public key: {e}"))?;
    let s = minisign_verify::Signature::decode(sig).map_err(|e| anyhow!("bad signature file: {e}"))?;
    pk.verify(data, &s, false).map_err(|e| anyhow!("signature verification failed: {e}"))
}

pub async fn install(cfg: &UpdateConfig, info: &UpdateInfo) -> Result<()> {
    let pubkey = if cfg.pubkey.trim().is_empty() { BUILTIN_PUBKEY.unwrap_or("").to_string() } else { cfg.pubkey.clone() };
    if pubkey.trim().is_empty() {
        bail!("no update signing key configured (settings → updates → public key); refusing to install an unverified binary");
    }
    let asset = info.asset.as_ref().ok_or_else(|| anyhow!("release has no asset {}", asset_name()))?;
    let sig = info.sig.as_ref().ok_or_else(|| anyhow!("release has no signature for {}", asset_name()))?;
    let c = client()?;
    let data = c.get(asset).send().await?.error_for_status()?.bytes().await?;
    let sig = c.get(sig).send().await?.error_for_status()?.text().await?;
    verify(&pubkey, &data, &sig)?;
    let exe = std::env::current_exe()?;
    let new = exe.with_extension("new");
    let old = exe.with_extension("old");
    std::fs::write(&new, &data).context("write new binary")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_file(&old);
    // Renaming a running executable is allowed on Windows and Unix.
    std::fs::rename(&exe, &old).context("move current binary aside")?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(e.into());
    }
    Ok(())
}

/// Exit so the service manager starts the new binary.
pub fn restart_self() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(1));
        tracing::info!("exiting for restart");
        std::process::exit(75);
    });
}

pub fn spawn_checker(st: Shared) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            let cfg = st.config.read().updates.clone();
            if cfg.check {
                if let Ok(info) = check(&cfg).await {
                    if info.newer {
                        st.events.emit("update", &info);
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(12 * 3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn asset_names() {
        let n = super::asset_name();
        assert!(n.starts_with("lservice-"));
    }
    #[test]
    fn rejects_bad_signature() {
        // minisign test vector (public key + signature for "test") from minisign-verify docs
        let pk = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let sig = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";
        assert!(super::verify(pk, b"not the signed content", sig).is_err());
    }
}
