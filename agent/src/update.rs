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
    let api = cfg.api.trim().trim_end_matches('/');
    check_at(if api.is_empty() { "https://api.github.com" } else { api }, cfg).await
}

/// Ask a GitHub-compatible API (`{api}/repos/{repo}/releases/latest`) for the latest release.
pub async fn check_at(api: &str, cfg: &UpdateConfig) -> Result<UpdateInfo> {
    let url = format!("{api}/repos/{}/releases/latest", cfg.repo);
    let v: serde_json::Value = client()?.get(&url).send().await?.error_for_status()?.json().await?;
    parse_release(&v)
}

fn parse_release(v: &serde_json::Value) -> Result<UpdateInfo> {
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
    install_to(&std::env::current_exe()?, cfg, info).await
}

/// Download the release asset and its signature, verify it, and swap it in for `exe`.
pub async fn install_to(exe: &std::path::Path, cfg: &UpdateConfig, info: &UpdateInfo) -> Result<()> {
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
    std::fs::rename(exe, &old).context("move current binary aside")?;
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(e.into());
    }
    Ok(())
}

/// Remove the binary an earlier update moved aside. It can't be deleted while the old
/// process runs (Windows), so this happens on the next start.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("old"));
    }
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
    use super::*;
    use axum::{routing::get, Json, Router};

    /// A fake release server: latest release 99.0.0 with this platform's asset, signed by `sk`.
    async fn serve(asset: Vec<u8>, sig: String) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let name = asset_name();
        let rel = serde_json::json!({
            "tag_name": "v99.0.0",
            "body": "notes",
            "html_url": format!("{base}/release"),
            "assets": [
                { "name": name, "browser_download_url": format!("{base}/dl/bin") },
                { "name": format!("{name}.minisig"), "browser_download_url": format!("{base}/dl/sig") },
                { "name": "lservice-other-os", "browser_download_url": format!("{base}/dl/other") },
            ],
        });
        let app = Router::new()
            .route("/repos/me/lservice/releases/latest", get(move || async move { Json(rel) }))
            .route("/dl/bin", get(move || async move { asset }))
            .route("/dl/sig", get(move || async move { sig }));
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        base
    }

    fn signed(data: &[u8]) -> (String, String) {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let sig = minisign::sign(Some(&kp.pk), &kp.sk, std::io::Cursor::new(data), None, None).unwrap();
        (kp.pk.to_base64(), sig.into_string())
    }

    #[tokio::test]
    async fn checks_downloads_verifies_and_swaps_the_binary() {
        let new_bin = b"#!new lservice build".to_vec();
        let (pubkey, sig) = signed(&new_bin);
        let base = serve(new_bin.clone(), sig).await;
        let cfg = UpdateConfig { repo: "me/lservice".into(), api: base.clone(), pubkey, ..Default::default() };
        let info = check(&cfg).await.unwrap();
        assert!(info.newer);
        assert_eq!(info.latest, "99.0.0");
        assert_eq!(info.current, env!("CARGO_PKG_VERSION"));

        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join(if cfg!(windows) { "lservice.exe" } else { "lservice" });
        std::fs::write(&exe, b"old build").unwrap();
        install_to(&exe, &cfg, &info).await.unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), new_bin);
        assert_eq!(std::fs::read(exe.with_extension("old")).unwrap(), b"old build");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111, 0o111);
        }
    }

    #[tokio::test]
    async fn refuses_a_binary_signed_by_another_key() {
        let new_bin = b"tampered".to_vec();
        let (_, sig) = signed(&new_bin);
        let (other_key, _) = signed(b"x");
        let base = serve(new_bin, sig).await;
        let cfg = UpdateConfig { repo: "me/lservice".into(), pubkey: other_key, ..Default::default() };
        let info = check_at(&base, &cfg).await.unwrap();
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("lservice");
        std::fs::write(&exe, b"old build").unwrap();
        assert!(install_to(&exe, &cfg, &info).await.unwrap_err().to_string().contains("signature"));
        // nothing was replaced
        assert_eq!(std::fs::read(&exe).unwrap(), b"old build");
        assert!(!exe.with_extension("new").exists());
    }

    #[tokio::test]
    async fn refuses_without_a_key() {
        let (_, sig) = signed(b"bin");
        let base = serve(b"bin".to_vec(), sig).await;
        let cfg = UpdateConfig { repo: "me/lservice".into(), pubkey: String::new(), ..Default::default() };
        let info = check_at(&base, &cfg).await.unwrap();
        if BUILTIN_PUBKEY.is_none() {
            let d = tempfile::tempdir().unwrap();
            assert!(install_to(&d.path().join("lservice"), &cfg, &info).await.unwrap_err().to_string().contains("no update signing key"));
        }
    }

    #[test]
    fn older_or_equal_releases_are_not_newer() {
        let v = serde_json::json!({ "tag_name": env!("CARGO_PKG_VERSION"), "assets": [] });
        assert!(!parse_release(&v).unwrap().newer);
        let v = serde_json::json!({ "tag_name": "v0.0.1", "assets": [] });
        assert!(!parse_release(&v).unwrap().newer);
        assert!(parse_release(&serde_json::json!({ "assets": [] })).is_err());
    }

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
