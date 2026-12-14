use crate::{
    actions::Actions, auth::AuthState, config::Config, db::Db, desktop::DesktopHub, events::Events, fs::FsJobs, paths::DataDir,
    shell::Terminals, sysmon::SysMon, tailscale::Tailscale,
};
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::Instant;

pub struct AppState {
    pub data: DataDir,
    pub config: RwLock<Config>,
    pub db: Db,
    pub events: Events,
    pub auth: AuthState,
    pub tailscale: Tailscale,
    pub terminals: Terminals,
    pub fs_jobs: FsJobs,
    pub actions: Actions,
    pub desktop: DesktopHub,
    pub sysmon: SysMon,
    pub started: Instant,
    pub port: u16,
    pub tls: bool,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn save_config(&self) -> anyhow::Result<()> {
        self.config.read().save(&self.data.config())
    }
}

/// Changes whenever the icon-relevant config changes, used to bust icon caches.
pub fn version_tag() -> String {
    env!("CARGO_PKG_VERSION").replace('.', "")
}
