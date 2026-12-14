//! `lservice setup`: first-run helper run by the installers (and by hand).
//!
//! 1. Publishes the server on the tailnet with `tailscale serve` (HTTPS on the PC's
//!    tailnet name), unless `--no-serve`.
//! 2. Shows the one-time claim code and the address to open, as text or (Windows, `--dialog`)
//!    as a message box that can open the page on this PC.
use crate::{auth, server};
use std::path::PathBuf;

pub struct Info {
    pub code: Option<String>,
    pub url: Option<String>,
    pub local_url: String,
    pub serve_error: Option<String>,
}

pub fn gather(data_dir: PathBuf, serve: bool) -> anyhow::Result<Info> {
    let st = server::open_state(data_dir, None, None)?;
    let code = auth::ensure_claim_code(&st);
    let port = st.config.read().port;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let (url, serve_error) = rt.block_on(async {
        if crate::tailscale::cli_path().is_none() {
            return (None, Some("Tailscale is not installed".to_string()));
        }
        let mut err = None;
        if serve {
            if let Err(e) = st.tailscale.enable_serve(port).await {
                err = Some(format!("tailscale serve: {e}"));
            }
        }
        let s = st.tailscale.status().await;
        (s["url"].as_str().map(String::from), err)
    });
    Ok(Info { code, url, local_url: format!("http://127.0.0.1:{port}/"), serve_error })
}

pub fn message(i: &Info) -> String {
    let mut m = String::new();
    match &i.url {
        Some(u) => m.push_str(&format!("Open {u} on your phone or another computer on your tailnet.\n")),
        None => m.push_str(&format!("Open {} on this PC (Tailscale isn't set up yet, so it is only reachable here).\n", i.local_url)),
    }
    if let Some(e) = &i.serve_error {
        m.push_str(&format!("Note: {e}\n"));
    }
    match &i.code {
        Some(c) => m.push_str(&format!("\nClaim code: {c}\n\nEnter it on the setup page and choose a password. It works once.")),
        None => m.push_str("\nThis PC is already set up. Sign in with your password or passkey."),
    }
    m
}

pub fn run(data_dir: PathBuf, dialog: bool, serve: bool) -> anyhow::Result<()> {
    let info = match gather(data_dir.clone(), serve) {
        Ok(i) => i,
        Err(e) => {
            // The data folder is admin-only on Windows: ask for elevation and try again.
            #[cfg(windows)]
            if dialog && !crate::platform::windows::is_elevated() {
                let mut args = vec!["--data-dir".to_string(), data_dir.display().to_string(), "setup".into(), "--dialog".into()];
                if !serve {
                    args.push("--no-serve".into());
                }
                return crate::platform::windows::relaunch_elevated(&args);
            }
            return Err(e);
        }
    };
    let text = message(&info);
    #[cfg(windows)]
    if dialog {
        let open = crate::platform::windows::ask_ok_cancel("LService is ready", &format!("{text}\n\nOpen the setup page on this PC now?"));
        if open {
            let _ = open::that_detached(info.url.as_deref().unwrap_or(&info.local_url));
        }
        return Ok(());
    }
    let _ = dialog;
    println!("{text}");
    Ok(())
}
