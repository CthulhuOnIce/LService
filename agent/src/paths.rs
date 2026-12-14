//! Platform-specific locations for LService data.
use std::path::PathBuf;

/// Directory holding config.toml, the database, action apps and logs.
///
/// Resolution order: `LSERVICE_DATA` env var, then a platform default:
/// - Windows: `%ProgramData%\LService`
/// - Linux as root: `/var/lib/lservice`, otherwise `$XDG_DATA_HOME/lservice`
/// - macOS: `~/Library/Application Support/LService`
pub fn default_data_dir() -> PathBuf {
    if let Ok(p) = std::env::var("LSERVICE_DATA") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    #[cfg(windows)]
    {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into());
        return PathBuf::from(base).join("LService");
    }
    #[cfg(target_os = "macos")]
    {
        return dirs::data_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("LService");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if nix::unistd::geteuid().is_root() {
            return PathBuf::from("/var/lib/lservice");
        }
        return dirs::data_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("lservice");
    }
    #[allow(unreachable_code)]
    PathBuf::from("lservice-data")
}

pub struct DataDir {
    pub root: PathBuf,
}

impl DataDir {
    pub fn new(root: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(root.join("apps"))?;
        std::fs::create_dir_all(root.join("logs"))?;
        std::fs::create_dir_all(root.join("uploads"))?;
        Ok(Self { root })
    }
    pub fn config(&self) -> PathBuf {
        self.root.join("config.toml")
    }
    pub fn db(&self) -> PathBuf {
        self.root.join("lservice.db")
    }
    pub fn apps(&self) -> PathBuf {
        self.root.join("apps")
    }
    pub fn uploads(&self) -> PathBuf {
        self.root.join("uploads")
    }
    pub fn claim_code(&self) -> PathBuf {
        self.root.join("claim-code.txt")
    }
}
