use crate::error::{OmogError, Result};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Every Vitals widget id accepted in `dashboard_vitals` (DESIGN-SPEC v2 section 7.6.2).
pub const VITALS_WIDGETS: &[&str] = &[
    "live_throughput",
    "active_swarms",
    "nvme_staging",
    "archive_space",
    "vetting_gate",
    "gpu_vram",
    "give_back_ratio",
];

/// Default Vitals strip: five boxes checked by default; GPU / VRAM and Give-Back Ratio are optional (off).
pub fn default_dashboard_vitals() -> Vec<String> {
    ["live_throughput", "active_swarms", "nvme_staging", "archive_space", "vetting_gate"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Normalizes a requested Vitals widget list: trims, lowercases, maps dashes to underscores,
/// drops duplicates (keeping first occurrence). Returns an error naming any unknown widget.
pub fn normalize_dashboard_vitals(list: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for raw in list {
        let id = raw.trim().to_ascii_lowercase().replace('-', "_");
        if id.is_empty() {
            continue;
        }
        if !VITALS_WIDGETS.contains(&id.as_str()) {
            return Err(OmogError::InvalidConfig(format!(
                "unknown dashboard vitals widget '{raw}'; expected one of {}",
                VITALS_WIDGETS.join(", ")
            )));
        }
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Default public BitTorrent announce trackers included when creating new .torrent files.
pub fn default_public_trackers() -> Vec<String> {
    [
        "udp://tracker.opentrackr.org:1337/announce",
        "udp://open.stealth.si:80/announce",
        "udp://tracker.torrent.eu.org:451/announce",
        "udp://open.demonii.com:1337/announce",
        "udp://exodus.desync.com:6969/announce",
        "https://tracker.tamersunion.org:443/announce",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Validates and normalizes a single BitTorrent tracker announce URL.
pub fn validate_tracker_url(raw: &str) -> Result<String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(OmogError::InvalidConfig("tracker URL cannot be empty".into()));
    }
    if t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(OmogError::InvalidConfig(format!(
            "invalid tracker URL '{t}': whitespace or control characters are not allowed"
        )));
    }
    let rest = t
        .strip_prefix("udp://")
        .or_else(|| t.strip_prefix("http://"))
        .or_else(|| t.strip_prefix("https://"))
        .or_else(|| t.strip_prefix("wss://"))
        .ok_or_else(|| {
            OmogError::InvalidConfig(format!(
                "invalid tracker URL '{t}': must start with udp://, http://, https://, or wss://"
            ))
        })?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.starts_with(':') {
        return Err(OmogError::InvalidConfig(format!(
            "invalid tracker URL '{t}': missing host"
        )));
    }
    Ok(t.to_string())
}

/// Validates and deduplicates a list of tracker URLs.
pub fn normalize_trackers(list: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for raw in list {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let clean = validate_tracker_url(t)?;
        if !out.contains(&clean) {
            out.push(clean);
        }
    }
    Ok(out)
}

/// Exact confirmation phrase required to explicitly disable malicious-code vetting.
pub const DISABLE_VETTING_PHRASE: &str = "DISABLE VETTING";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OmogConfig {
    /// Storage layout preset: "two_tier" | "single_drive" | "custom"
    pub storage_layout: String,
    pub staging_dir: PathBuf,
    pub quarantine_dir: PathBuf,
    pub state_dir: PathBuf,
    /// When false, verified items remain in staging/verified (no archive tier required).
    pub archive_enabled: bool,
    pub weights_library_dir: PathBuf,
    /// When false, curated AI tools share weights_library_dir instead of a separate folder.
    pub separate_tools_dir: bool,
    pub tools_library_dir: PathBuf,
    pub bind_addrs: Vec<String>,
    pub bind_interface: Option<String>,
    /// BitTorrent TCP listen port (default 6881; valid 1024..=65535; applies on daemon restart).
    pub bt_listen_port: u16,
    /// Enable UPnP automatic port forwarding for the BitTorrent listener (default true; applies on restart).
    pub bt_upnp_enabled: bool,
    /// Default public tracker announce URLs embedded when creating new .torrent files.
    pub default_trackers: Vec<String>,
    pub omarchy_theme_dir: PathBuf,
    pub default_theme_mode: String,
    pub theme_follow_omarchy: bool,
    pub rig_vram_gb: f32,
    pub nvme_seeding_quota_gb: u64,
    pub archive_free_floor_gb: u64,
    /// Malicious-code vetting gate. Defaults to ON (true).
    /// Turning OFF requires explicit confirmation ("DISABLE VETTING") and flags promoted/seeded items as `unvetted`.
    pub vetting_enabled: bool,
    /// Community Give-Back Seeding. Strictly opt-in (OFF by default).
    pub give_back_enabled: bool,
    pub give_back_max_ratio: f64,
    pub give_back_disk_cap_gb: u64,
    pub give_back_rare_threshold: u32,
    pub setup_completed: bool,
    /// Web UI theme selection. "auto" = Follow Active Omarchy Theme (default).
    /// Other values are theme ids from GET /v1/themes (e.g. "omarchy-tokyo-night", "dark", "light", "high-contrast").
    pub web_theme: String,
    /// Policy & Access news. Strictly opt-in (OFF by default).
    /// While OFF, policy feeds are never fetched (zero network calls) and policy items are never returned.
    pub news_policy_enabled: bool,
    /// Dashboard NEWS ticker visibility (Settings -> 02 Dashboard & Vitals). ON by default.
    pub show_news_ticker: bool,
    /// Enabled Dashboard Vitals widgets, in display order (Settings -> 02 Dashboard & Vitals).
    pub dashboard_vitals: Vec<String>,
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// XDG base directory: `$VAR` when set to an absolute path, otherwise `$HOME/<fallback>`.
fn xdg_dir(var: &str, home: &Path, fallback: &str) -> PathBuf {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => home.join(fallback),
    }
}

impl Default for OmogConfig {
    fn default() -> Self {
        let home = home_dir();
        let data = xdg_dir("XDG_DATA_HOME", &home, ".local/share").join("omog");
        Self {
            storage_layout: "single_drive".to_string(),
            staging_dir: data.join("torrents/incomplete"),
            quarantine_dir: data.join("torrents/quarantine"),
            state_dir: xdg_dir("XDG_STATE_HOME", &home, ".local/state").join("omog"),
            archive_enabled: true,
            weights_library_dir: data.join("library/models"),
            separate_tools_dir: true,
            tools_library_dir: data.join("library/tools"),
            bind_addrs: vec!["127.0.0.1:7879".to_string()],
            bind_interface: None,
            bt_listen_port: 6881,
            bt_upnp_enabled: true,
            default_trackers: default_public_trackers(),
            omarchy_theme_dir: home.join(".local/state/omarchy/current"),
            default_theme_mode: "omarchy".to_string(),
            theme_follow_omarchy: true,
            rig_vram_gb: 110.0,
            nvme_seeding_quota_gb: 500,
            archive_free_floor_gb: 200,
            vetting_enabled: true,
            give_back_enabled: false,
            give_back_max_ratio: 3.0,
            give_back_disk_cap_gb: 500,
            give_back_rare_threshold: 5,
            setup_completed: false,
            web_theme: "auto".to_string(),
            news_policy_enabled: false,
            show_news_ticker: true,
            dashboard_vitals: default_dashboard_vitals(),
        }
    }
}

/// Validates any request to disable malicious-code vetting.
/// Turning vetting ON always succeeds; turning vetting OFF requires the exact confirmation phrase.
pub fn validate_vetting_override(vetting_enabled: bool, confirm_phrase: Option<&str>) -> Result<()> {
    if vetting_enabled {
        return Ok(());
    }
    let provided = confirm_phrase.unwrap_or("").trim();
    if provided != DISABLE_VETTING_PHRASE {
        return Err(OmogError::ConfirmationRequired(format!(
            "Disabling malicious-code vetting requires explicit confirmation phrase '{DISABLE_VETTING_PHRASE}'. Items promoted or seeded while vetting is off are automatically flagged as 'unvetted'."
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedEnvironment {
    pub detected_layout: String,
    pub vault_exists: bool,
    pub expansion_models_exists: bool,
    pub expansion_tools_exists: bool,
    pub omarchy_theme_present: bool,
    pub recommended_vram_gb: f32,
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

    pub fn effective_tools_dir(&self) -> PathBuf {
        if self.separate_tools_dir {
            self.tools_library_dir.clone()
        } else {
            self.weights_library_dir.join("AI-Tools")
        }
    }

    pub fn detect_environment(&self) -> DetectedEnvironment {
        let vault_exists = self.staging_dir.exists();
        let expansion_models_exists =
            self.weights_library_dir.exists();
        let expansion_tools_exists =
            self.effective_tools_dir().exists();
        let omarchy_theme_present = self.omarchy_theme_dir.join("theme/colors.toml").exists();
        let detected_layout = if vault_exists && expansion_models_exists {
            "two_tier"
        } else {
            "single_drive"
        }
        .to_string();

        DetectedEnvironment {
            detected_layout,
            vault_exists,
            expansion_models_exists,
            expansion_tools_exists,
            omarchy_theme_present,
            recommended_vram_gb: self.rig_vram_gb,
        }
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
        cfg.normalize_v2_fields();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, path: Option<&Path>) -> Result<PathBuf> {
        self.validate()?;
        let file_path = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_config_path);
        if let Some(parent) = file_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Merge into the existing document so unknown / unrelated keys survive a settings save.
        let mut doc: toml::Table = if file_path.exists() {
            let text = std::fs::read_to_string(&file_path)?;
            if text.trim().is_empty() {
                toml::Table::new()
            } else {
                toml::from_str(&text).map_err(|e| {
                    OmogError::InvalidConfig(format!(
                        "existing config {} is not valid TOML ({e}); refusing to overwrite it",
                        file_path.display()
                    ))
                })?
            }
        } else {
            toml::Table::new()
        };
        let fresh: toml::Table = toml::from_str(&toml::to_string_pretty(self)?)?;
        for (k, v) in fresh {
            doc.insert(k, v);
        }
        // Optional keys omitted by serialization (None) must be removed, not kept from the old file.
        if self.bind_interface.is_none() {
            doc.remove("bind_interface");
        }
        let body = toml::to_string_pretty(&doc)?;
        // Atomic write: temp file in the same directory, then rename over the target.
        let tmp_path = file_path.with_extension(format!(
            "toml.tmp-{}",
            std::process::id()
        ));
        std::fs::write(&tmp_path, body)?;
        if let Err(e) = std::fs::rename(&tmp_path, &file_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.into());
        }
        Ok(file_path)
    }

    /// Fills v2 defaults for blank values loaded from older config files.
    pub fn normalize_v2_fields(&mut self) {
        if self.web_theme.trim().is_empty() {
            self.web_theme = "auto".to_string();
        }
        self.web_theme = self.web_theme.trim().to_ascii_lowercase();
        if let Ok(v) = normalize_dashboard_vitals(&self.dashboard_vitals) {
            self.dashboard_vitals = v;
        }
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
            return Err(OmogError::InvalidConfig(
                "bind_addrs must contain at least one loopback or Tailscale address".into(),
            ));
        }
        for raw in &self.bind_addrs {
            let addr: SocketAddr = raw.parse().map_err(|e| {
                OmogError::InvalidConfig(format!("invalid bind address '{raw}': {e}"))
            })?;
            if addr.ip().is_unspecified() {
                return Err(OmogError::InvalidConfig(format!(
                    "refusing to bind control plane to unspecified address '{raw}'; use 127.0.0.1 or a Tailscale IP"
                )));
            }
        }
        if self.bt_listen_port < 1024 {
            return Err(OmogError::InvalidConfig(format!(
                "bt_listen_port {} is out of range; expected 1024..=65535",
                self.bt_listen_port
            )));
        }
        normalize_trackers(&self.default_trackers)?;
        normalize_dashboard_vitals(&self.dashboard_vitals)?;
        if !matches!(
            self.storage_layout.as_str(),
            "two_tier" | "single_drive" | "custom"
        ) {
            return Err(OmogError::InvalidConfig(format!(
                "invalid storage_layout '{}'; expected two_tier, single_drive, or custom",
                self.storage_layout
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_is_atomic_and_preserves_unknown_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "# user note\nfuture_option = \"keep-me\"\nvetting_enabled = true\n").unwrap();
        let cfg = OmogConfig { rig_vram_gb: 64.0, ..Default::default() };
        cfg.save(Some(&path)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("keep-me"), "{text}");
        let reloaded: OmogConfig = toml::from_str(&text).unwrap();
        assert_eq!(reloaded.rig_vram_gb, 64.0);
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(leftovers.len(), 1, "no temp file left behind: {leftovers:?}");
    }

    #[test]
    fn save_refuses_to_overwrite_unparseable_config() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "this is = = broken").unwrap();
        assert!(OmogConfig::default().save(Some(&path)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "this is = = broken");
    }

    #[test]
    fn rejects_unspecified_bind_addr() {
        let mut cfg = OmogConfig { bind_addrs: vec!["0.0.0.0:7879".into()], ..Default::default() };
        assert!(cfg.validate().is_err());

        cfg.bind_addrs = vec!["[::]:7879".into()];
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn accepts_loopback_and_tailscale() {
        let cfg = OmogConfig { bind_addrs: vec!["127.0.0.1:7879".into(), "100.64.0.10:7879".into()], ..Default::default() };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn v2_defaults_theme_auto_policy_off_ticker_on_and_five_vitals() {
        let cfg = OmogConfig::default();
        assert_eq!(cfg.web_theme, "auto");
        assert!(!cfg.news_policy_enabled);
        assert!(cfg.show_news_ticker);
        assert_eq!(cfg.dashboard_vitals, default_dashboard_vitals());
        assert_eq!(cfg.dashboard_vitals.len(), 5);
    }

    #[test]
    fn old_config_without_v2_keys_loads_v2_defaults() {
        let cfg: OmogConfig = toml::from_str("vetting_enabled = true\nsetup_completed = true\n").unwrap();
        assert_eq!(cfg.web_theme, "auto");
        assert!(!cfg.news_policy_enabled);
        assert!(cfg.show_news_ticker);
        assert_eq!(cfg.dashboard_vitals.len(), 5);
    }

    #[test]
    fn vitals_normalization_dedupes_and_rejects_unknown() {
        let v = normalize_dashboard_vitals(&["GPU-VRAM".into(), "live_throughput".into(), "gpu_vram".into()]).unwrap();
        assert_eq!(v, vec!["gpu_vram".to_string(), "live_throughput".to_string()]);
        assert!(normalize_dashboard_vitals(&["weather".into()]).is_err());
    }

    #[test]
    fn defaults_vetting_on_and_give_back_off() {
        let cfg = OmogConfig::default();
        assert!(cfg.vetting_enabled);
        assert!(!cfg.give_back_enabled);
        assert_eq!(cfg.give_back_max_ratio, 3.0);
        assert_eq!(cfg.give_back_disk_cap_gb, 500);
    }

    #[test]
    fn disable_vetting_requires_exact_confirmation() {
        assert!(validate_vetting_override(true, None).is_ok());
        assert!(validate_vetting_override(false, None).is_err());
        assert!(validate_vetting_override(false, Some("disable vetting")).is_err());
        assert!(validate_vetting_override(false, Some("DISABLE VETTING")).is_ok());
    }

    #[test]
    fn bt_port_upnp_and_trackers_defaults_save_load_and_validate() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let mut cfg = OmogConfig::default();
        assert_eq!(cfg.bt_listen_port, 6881);
        assert!(cfg.bt_upnp_enabled);
        assert!(!cfg.default_trackers.is_empty());

        cfg.bt_listen_port = 51413;
        cfg.bt_upnp_enabled = false;
        cfg.default_trackers = vec![
            "udp://tracker.opentrackr.org:1337/announce".into(),
            "https://tracker.tamersunion.org:443/announce".into(),
        ];
        cfg.save(Some(&path)).unwrap();
        let loaded = OmogConfig::load(Some(&path)).unwrap();
        assert_eq!(loaded.bt_listen_port, 51413);
        assert!(!loaded.bt_upnp_enabled);
        assert_eq!(loaded.default_trackers, cfg.default_trackers);

        let bad_port = OmogConfig { bt_listen_port: 80, ..Default::default() };
        assert!(bad_port.validate().is_err());

        let bad_tracker = OmogConfig { default_trackers: vec!["ftp://invalid.example/announce".into()], ..Default::default() };
        assert!(bad_tracker.validate().is_err());

        let dedup = normalize_trackers(&[
            "udp://tracker.opentrackr.org:1337/announce".into(),
            "  udp://tracker.opentrackr.org:1337/announce  ".into(),
            "".into(),
        ])
        .unwrap();
        assert_eq!(dedup.len(), 1);
    }
}
