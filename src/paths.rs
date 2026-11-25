use std::path::PathBuf;

use color_eyre::eyre::{Result, eyre};
use directories::ProjectDirs;

pub struct Paths {
    pub config: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl Paths {
    pub fn resolve(config_override: Option<PathBuf>) -> Result<Self> {
        let dirs = ProjectDirs::from("", "", "kanso")
            .ok_or_else(|| eyre!("could not determine the home directory"))?;
        let cache_dir = dirs.cache_dir().to_owned();
        let state_dir = dirs
            .state_dir()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| cache_dir.clone());
        Ok(Self {
            config: config_override.unwrap_or_else(|| dirs.config_dir().join("config.toml")),
            cache_dir,
            state_dir,
        })
    }

    pub fn cache_db(&self) -> PathBuf {
        self.cache_dir.join("cache.sqlite")
    }

    /// Per-ticket files handed to Claude, e.g. `sessions/KAN-1/context.md`.
    pub fn sessions_dir(&self) -> PathBuf {
        self.cache_dir.join("sessions")
    }

    pub fn log_file(&self) -> PathBuf {
        self.state_dir.join("kanso.log")
    }

    pub fn create_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.cache_dir)?;
        std::fs::create_dir_all(&self.state_dir)
    }
}
