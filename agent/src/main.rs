//! LService — self-hosted remote access for your own PCs.
//!
//! One binary, several roles:
//! - `lservice run`           foreground server (development, Linux/macOS user sessions)
//! - `lservice service ...`   install/uninstall/start/stop as an OS service
//! - `lservice desktop-helper` (Windows) per-session capture/input helper started by the service
//! - `lservice claim-code` / `reset-owner`  first-run and recovery helpers
// Platform code returns early under #[cfg]; the fallbacks after it are unreachable on some OSes.
#![allow(unreachable_code, unused_attributes)]
// Helpers used by only some OS backends are dead code on the others.
#![allow(dead_code)]
mod actions;
mod api;
mod auth;
mod config;
mod db;
mod desktop;
mod events;
mod fs;
mod icon;
mod paths;
mod platform;
mod server;
mod setup;
mod shell;
mod state;
mod sysmon;
mod tailscale;
mod update;
mod web;
mod zipstream;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "lservice", version, about = "Self-hosted remote access: desktop, terminal, files, tasks, editor and action apps")]
struct Cli {
    /// Data directory (config, database, action apps). Defaults to a per-platform location.
    #[arg(long, global = true, env = "LSERVICE_DATA")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the server in the foreground.
    Run {
        /// Override the bind address (e.g. 0.0.0.0 or a Tailscale IP).
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Manage the OS service (Windows service, systemd unit, launchd agent).
    Service {
        #[command(subcommand)]
        action: ServiceCmd,
    },
    /// Print the one-time claim code for an unclaimed instance.
    ClaimCode,
    /// First-run helper: publish on the tailnet with `tailscale serve` and show the claim code.
    Setup {
        /// Show a dialog instead of printing (Windows installer).
        #[arg(long)]
        dialog: bool,
        /// Don't configure `tailscale serve`.
        #[arg(long)]
        no_serve: bool,
    },
    /// Forget the owner (password, passkeys, TOTP, Tailscale binding) and issue a new claim code.
    ResetOwner,
    /// Windows only: capture/input helper running inside a user session (started by the service).
    #[command(hide = true)]
    DesktopHelper {
        #[arg(long)]
        pipe: String,
    },
    /// Windows only: small actions run inside the user's session on behalf of the service
    /// (open a file or URL, lock, turn the monitors off).
    #[command(hide = true)]
    UserAction {
        action: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Check GitHub releases and install a newer signed build.
    Update {
        #[arg(long)]
        check_only: bool,
    },
}

#[derive(Subcommand, Clone, Copy)]
pub enum ServiceCmd {
    Install,
    Uninstall,
    Start,
    Stop,
    Status,
    /// Entry point used by the Windows service control manager.
    #[command(hide = true)]
    WinMain,
}

fn init_logging(data: Option<&std::path::Path>) {
    use tracing_subscriber::{fmt, prelude::*, EnvFilter};
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,hyper=warn,webrtc=warn,webrtc_ice=error,webrtc_dtls=error,webrtc_sctp=error,webrtc_data=error,webrtc_mdns=error,webrtc_srtp=error,webrtc_util=error"));
    let stdout = fmt::layer().with_target(false);
    let file = data.and_then(|d| {
        let p = d.join("logs");
        std::fs::create_dir_all(&p).ok()?;
        let f = std::fs::OpenOptions::new().create(true).append(true).open(p.join("lservice.log")).ok()?;
        Some(fmt::layer().with_ansi(false).with_writer(std::sync::Mutex::new(f)))
    });
    let _ = tracing_subscriber::registry().with(filter).with(stdout).with(file).try_init();
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let data_dir = cli.data_dir.clone().unwrap_or_else(paths::default_data_dir);
    match cli.cmd.unwrap_or(Cmd::Run { bind: None, port: None }) {
        Cmd::Run { bind, port } => {
            init_logging(Some(&data_dir));
            server::run_blocking(data_dir, bind, port, None)
        }
        Cmd::Service { action } => {
            if matches!(action, ServiceCmd::WinMain) {
                init_logging(Some(&data_dir));
            } else {
                init_logging(None);
            }
            platform::service::handle(action, data_dir)
        }
        Cmd::ClaimCode => {
            let st = server::open_state(data_dir, None, None)?;
            match auth::ensure_claim_code(&st) {
                Some(c) => println!("{c}"),
                None => println!("This instance is already claimed. Use `lservice reset-owner` to start over."),
            }
            Ok(())
        }
        Cmd::Setup { dialog, no_serve } => {
            init_logging(None);
            setup::run(data_dir, dialog, !no_serve)
        }
        Cmd::ResetOwner => {
            let st = server::open_state(data_dir, None, None)?;
            auth::reset_owner(&st);
            let code = auth::ensure_claim_code(&st).unwrap_or_default();
            println!("Owner reset. New claim code: {code}");
            Ok(())
        }
        Cmd::DesktopHelper { pipe } => {
            init_logging(None);
            desktop::helper_main(&pipe)
        }
        Cmd::UserAction { action, args } => {
            #[cfg(windows)]
            {
                platform::windows::user_action(&action, &args)
            }
            #[cfg(not(windows))]
            {
                let _ = (action, args);
                anyhow::bail!("user-action is only used on Windows")
            }
        }
        Cmd::Update { check_only } => {
            init_logging(None);
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(async {
                let cfg = config::Config::load(&paths::DataDir::new(data_dir)?.config())?;
                let info = update::check(&cfg.updates).await?;
                println!("current {} latest {}", env!("CARGO_PKG_VERSION"), info.latest);
                if info.newer && !check_only {
                    update::install(&cfg.updates, &info).await?;
                    println!("installed; restart the service to use it");
                }
                anyhow::Ok(())
            })
        }
    }
}
