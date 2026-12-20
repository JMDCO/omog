use crate::error::{OmogError, Result};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OmogConfig {
    pub staging_dir: PathBuf,
    pub quarantine_dir: PathBuf,
    pub state_dir: PathBuf,
    pub weights_library_dir: PathBuf,
    pub tools_library_dir: PathBuf,
    pub bind_addrs: Vec<String>,
    pub bind_interface: Option<String>,
    pub omarchy_theme_dir: PathBuf,
    pub default_theme_mode: String,
    pub rig_vram_gb: f32,
    pub nvme_seeding_quota_gb: u64,
}

impl Default for OmogConfig {
    fn default() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Self {
            staging_dir: PathBuf::from("/mnt/Vault/torrents/incomplete"),
            quarantine_dir: PathBuf::from("/mnt/Vault/torrents/quarantine"),
            state_dir: PathBuf::from("/mnt/Vault/torrents/state"),
            weights_library_dir: PathBuf::from("/mnt/Expansion/Models"),
            tools_library_dir: PathBuf::from("/mnt/Expansion/AI-Tools"),
            bind_addrs: vec!["127.0.0.1:7879".to_string()],
            bind_interface: None,
            omarchy_theme_dir: home.join(".local/state/omarchy/current"),
            default_theme_mode: "omarchy".to_string(),
            rig_vram_gb: 110.0,
            nvme_seeding_quota_gb: 250,
        }
    }
}

impl OmogConfig {
    pub fn default_config_path() -> PathBuf {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            PathBuf::from(xdg).join("omog/config.toml")
        } else if let Some(home) = std::env::var_os("HOME") {
            PathBuf::from(home).join(".config/omog/config.toml")
        } else {
            PathBuf::from("/tmp/omog/config.toml")
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.state_dir.join("omog.db")
    }

    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut cfg = Self::default();
        let file_path = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_config_path);
        if file_path.exists() {
            let text = std::fs::read_to_string(&file_path)?;
            cfg = toml::from_str(&text)?;
        }
        cfg.apply_env_overrides();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("OMOG_STAGING_DIR") {
            self.staging_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("OMOG_QUARANTINE_DIR") {
            self.quarantine_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("OMOG_STATE_DIR") {
            self.state_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("OMOG_WEIGHTS_LIBRARY_DIR") {
            self.weights_library_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("OMOG_TOOLS_LIBRARY_DIR") {
            self.tools_library_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("OMOG_BIND_ADDRS") {
            let addrs: Vec<String> = v
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !addrs.is_empty() {
                self.bind_addrs = addrs;
            }
        }
        if let Ok(v) = std::env::var("OMOG_BIND_INTERFACE")
            && !v.trim().is_empty()
        {
            self.bind_interface = Some(v.trim().to_string());
        }
        if let Ok(v) = std::env::var("OMOG_RIG_VRAM_GB")
            && let Ok(parsed) = v.parse::<f32>()
        {
            self.rig_vram_gb = parsed;
        }
    }

    /// Enforce safety invariant: never bind the control plane to 0.0.0.0 or [::].
    pub fn validate(&self) -> Result<()> {
        if self.bind_addrs.is_empty() {
            return Err(OmogError::Config("bind_addrs must not be empty".into()));
        }
        for raw in &self.bind_addrs {
            let addr: SocketAddr = raw.parse().map_err(|e| {
                OmogError::Config(format!("invalid bind address '{raw}': {e}"))
            })?;
            if addr.ip().is_unspecified() {
                return Err(OmogError::Config(format!(
                    "refusing to bind control plane to unspecified address '{raw}'; use 127.0.0.1 or a Tailscale IP"
                )));
            }
        }
        Ok(())
    }

    pub fn parsed_bind_addrs(&self) -> Result<Vec<SocketAddr>> {
        self.validate()?;
        self.bind_addrs
            .iter()
            .map(|raw| {
                raw.parse::<SocketAddr>()
                    .map_err(|e| OmogError::Config(format!("invalid bind address '{raw}': {e}")))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wildcard_bind() {
        let cfg = OmogConfig {
            bind_addrs: vec!["0.0.0.0:7879".into()],
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn accepts_loopback_and_tailscale() {
        let cfg = OmogConfig {
            bind_addrs: vec!["127.0.0.1:7879".into(), "100.92.177.57:7879".into()],
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
    }
}
