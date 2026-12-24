use crate::error::{OmogError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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

fn default_true() -> bool {
    true
}

fn default_feed_format() -> String {
    "auto".to_string()
}

fn default_poll_interval_minutes() -> u64 {
    60
}

/// Structured tracker entry for Settings 07 Trackers (built-in + custom, per-tracker enable/disable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerEntry {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub builtin: bool,
}

pub fn tracker_scheme(url: &str) -> &'static str {
    if url.starts_with("udp://") {
        "udp"
    } else if url.starts_with("https://") {
        "https"
    } else if url.starts_with("http://") {
        "http"
    } else if url.starts_with("wss://") {
        "wss"
    } else {
        "other"
    }
}

pub fn default_tracker_entries() -> Vec<TrackerEntry> {
    [
        ("udp://tracker.opentrackr.org:1337/announce", "OpenTrackr"),
        ("udp://open.stealth.si:80/announce", "Open Stealth"),
        ("udp://tracker.torrent.eu.org:451/announce", "Torrent.eu.org"),
        ("udp://open.demonii.com:1337/announce", "Open Demonii"),
        ("udp://exodus.desync.com:6969/announce", "Exodus Desync"),
        ("https://tracker.tamersunion.org:443/announce", "Tamers Union"),
    ]
    .iter()
    .map(|(url, name)| TrackerEntry {
        url: (*url).to_string(),
        name: Some((*name).to_string()),
        enabled: true,
        builtin: true,
    })
    .collect()
}

/// Validates and deduplicates structured tracker entries.
pub fn normalize_tracker_entries(entries: &[TrackerEntry]) -> Result<Vec<TrackerEntry>> {
    let builtins = default_public_trackers();
    let mut out: Vec<TrackerEntry> = Vec::new();
    for entry in entries {
        let url = validate_tracker_url(&entry.url)?;
        if out.iter().any(|e| e.url == url) {
            continue;
        }
        let name = entry
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let is_builtin = entry.builtin || builtins.contains(&url);
        out.push(TrackerEntry {
            url,
            name,
            enabled: entry.enabled,
            builtin: is_builtin,
        });
    }
    Ok(out)
}

/// User-added custom news feed persisted in config.toml.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomNewsFeed {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub url: String,
    pub kind: String,
    #[serde(default = "default_feed_format")]
    pub format: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_poll_interval_minutes")]
    pub poll_interval_minutes: u64,
}

pub fn validate_news_feed_url(raw: &str) -> Result<String> {
    let u = raw.trim();
    if u.is_empty() {
        return Err(OmogError::InvalidConfig("feed URL cannot be empty".into()));
    }
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(OmogError::InvalidConfig(format!(
            "invalid feed URL '{u}': whitespace or control characters are not allowed"
        )));
    }
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))
        .ok_or_else(|| {
            OmogError::InvalidConfig(format!(
                "invalid feed URL '{u}': must start with http:// or https://"
            ))
        })?;
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.starts_with(':') {
        return Err(OmogError::InvalidConfig(format!(
            "invalid feed URL '{u}': missing host"
        )));
    }
    Ok(u.to_string())
}

fn slugify_feed_id(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "custom-feed".to_string()
    } else {
        format!("custom-{trimmed}")
    }
}

pub fn normalize_custom_news_feeds(feeds: &[CustomNewsFeed]) -> Result<Vec<CustomNewsFeed>> {
    let mut out: Vec<CustomNewsFeed> = Vec::new();
    for raw in feeds {
        let name = raw.name.trim().to_string();
        if name.is_empty() {
            return Err(OmogError::InvalidConfig("custom feed name cannot be empty".into()));
        }
        let url = validate_news_feed_url(&raw.url)?;
        let kind = match raw.kind.trim().to_ascii_lowercase().as_str() {
            "models" | "model" => "models",
            "tools" | "tool" => "tools",
            "datasets" | "dataset" => "datasets",
            "policy" | "policy_access" => "policy",
            other => {
                return Err(OmogError::InvalidConfig(format!(
                    "invalid custom feed category '{other}'; expected models, tools, datasets, or policy"
                )));
            }
        }
        .to_string();
        let format = match raw.format.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => "auto",
            "rss" => "rss",
            "atom" => "atom",
            "json" => "json",
            other => {
                return Err(OmogError::InvalidConfig(format!(
                    "invalid custom feed format '{other}'; expected auto, rss, atom, or json"
                )));
            }
        }
        .to_string();
        let poll_interval_minutes = if raw.poll_interval_minutes == 0 {
            60
        } else if !(5..=1440).contains(&raw.poll_interval_minutes) {
            return Err(OmogError::InvalidConfig(format!(
                "poll_interval_minutes {} is out of range; expected 5..=1440",
                raw.poll_interval_minutes
            )));
        } else {
            raw.poll_interval_minutes
        };
        let mut id = raw.id.trim().to_ascii_lowercase();
        if id.is_empty() {
            id = slugify_feed_id(&name);
        }
        let base_id = id.clone();
        let mut suffix = 2usize;
        while out.iter().any(|e| e.id == id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        out.push(CustomNewsFeed {
            id,
            name,
            url,
            kind,
            format,
            enabled: raw.enabled,
            poll_interval_minutes,
        });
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
    /// When true, datasets are archived in datasets_library_dir; when false (default) they share
    /// the main Models / weights library directory.
    pub separate_datasets_dir: bool,
    /// Datasets archive folder used when separate_datasets_dir is true. When a config.toml omits
    /// it, it defaults to a "Datasets" folder beside weights_library_dir (see load()).
    pub datasets_library_dir: PathBuf,
    pub bind_addrs: Vec<String>,
    pub bind_interface: Option<String>,
    /// BitTorrent TCP listen port (default 6881; valid 1024..=65535; applies on daemon restart).
    pub bt_listen_port: u16,
    /// Enable UPnP automatic port forwarding for the BitTorrent listener (default true; applies on restart).
    pub bt_upnp_enabled: bool,
    /// Default public tracker announce URLs embedded when creating new .torrent files (active URLs).
    pub default_trackers: Vec<String>,
    /// Structured tracker entries (built-in + custom, with per-tracker enabled flags).
    /// When empty (legacy config.toml), resolved dynamically from default_public_trackers + default_trackers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trackers: Vec<TrackerEntry>,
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
    /// Per-feed enabled/disabled overrides for built-in starter news feeds (feed_id -> enabled).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub news_feed_overrides: BTreeMap<String, bool>,
    /// User-added custom news feeds (Settings -> 06 News & Policy Feeds).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_news_feeds: Vec<CustomNewsFeed>,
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
            separate_datasets_dir: false,
            datasets_library_dir: data.join("library/Datasets"),
            bind_addrs: vec!["127.0.0.1:7879".to_string()],
            bind_interface: None,
            bt_listen_port: 6881,
            bt_upnp_enabled: true,
            default_trackers: default_public_trackers(),
            trackers: Vec::new(),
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
            news_feed_overrides: BTreeMap::new(),
            custom_news_feeds: Vec::new(),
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

/// Default separate Datasets folder: "Datasets" beside the Models library.
pub fn default_datasets_dir_beside(weights_library_dir: &Path) -> PathBuf {
    match weights_library_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join("Datasets"),
        _ => weights_library_dir.join("Datasets"),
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

    /// Datasets archive directory: the separate Datasets folder when enabled, otherwise the
    /// main Models / weights library directory.
    pub fn effective_datasets_dir(&self) -> PathBuf {
        if self.separate_datasets_dir {
            self.datasets_library_dir.clone()
        } else {
            self.weights_library_dir.clone()
        }
    }

    pub fn effective_tools_dir(&self) -> PathBuf {
        if self.separate_tools_dir {
            self.tools_library_dir.clone()
        } else {
            self.weights_library_dir.join("AI-Tools")
        }
    }

    /// Unified Storage Mode for Settings 03 ("two_tier" | "single_drive" | "staging_only").
    pub fn storage_mode(&self) -> &'static str {
        if !self.archive_enabled {
            "staging_only"
        } else if self.storage_layout == "single_drive" {
            "single_drive"
        } else {
            "two_tier"
        }
    }

    /// Resolves structured tracker entries with 100% backwards compatibility for legacy config.toml
    /// files that only specify default_trackers.
    pub fn resolved_trackers(&self) -> Vec<TrackerEntry> {
        if !self.trackers.is_empty() {
            let builtins = default_public_trackers();
            return self
                .trackers
                .iter()
                .map(|t| TrackerEntry {
                    url: t.url.clone(),
                    name: t.name.clone(),
                    enabled: t.enabled,
                    builtin: t.builtin || builtins.contains(&t.url),
                })
                .collect();
        }
        let mut out: Vec<TrackerEntry> = default_tracker_entries()
            .into_iter()
            .map(|mut t| {
                t.enabled = self.default_trackers.contains(&t.url);
                t
            })
            .collect();
        for url in &self.default_trackers {
            if !out.iter().any(|t| t.url == *url) {
                out.push(TrackerEntry {
                    url: url.clone(),
                    name: None,
                    enabled: true,
                    builtin: false,
                });
            }
        }
        out
    }

    /// Active (enabled) tracker announce URLs used when generating .torrent files and magnet URIs.
    pub fn active_trackers(&self) -> Vec<String> {
        self.resolved_trackers()
            .into_iter()
            .filter(|t| t.enabled)
            .map(|t| t.url)
            .collect()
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
        let mut datasets_dir_in_file = false;
        if file_path.exists() {
            let text = std::fs::read_to_string(&file_path)?;
            cfg = toml::from_str(&text)?;
            datasets_dir_in_file = toml::from_str::<toml::Table>(&text)
                .map(|t| t.contains_key("datasets_library_dir"))
                .unwrap_or(false);
        }
        cfg.apply_env_overrides();
        // Older config.toml files omit datasets_library_dir: default it to a "Datasets"
        // sibling of the (possibly custom) Models library instead of the XDG default.
        if !datasets_dir_in_file {
            cfg.datasets_library_dir = default_datasets_dir_beside(&cfg.weights_library_dir);
        }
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
        // Optional keys omitted by serialization (None / empty) must be removed, not kept from the old file.
        if self.bind_interface.is_none() {
            doc.remove("bind_interface");
        }
        if self.trackers.is_empty() {
            doc.remove("trackers");
        }
        if self.news_feed_overrides.is_empty() {
            doc.remove("news_feed_overrides");
        }
        if self.custom_news_feeds.is_empty() {
            doc.remove("custom_news_feeds");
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
        if !self.trackers.is_empty()
            && let Ok(norm) = normalize_tracker_entries(&self.trackers)
        {
            self.trackers = norm;
            self.default_trackers = self.active_trackers();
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
        if !self.trackers.is_empty() {
            normalize_tracker_entries(&self.trackers)?;
        }
        if !self.custom_news_feeds.is_empty() {
            normalize_custom_news_feeds(&self.custom_news_feeds)?;
        }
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

    #[test]
    fn storage_mode_maps_layouts_and_legacy_custom_cleanly() {
        let two = OmogConfig { storage_layout: "two_tier".into(), archive_enabled: true, ..Default::default() };
        assert_eq!(two.storage_mode(), "two_tier");

        let single = OmogConfig { storage_layout: "single_drive".into(), archive_enabled: true, ..Default::default() };
        assert_eq!(single.storage_mode(), "single_drive");

        let staging = OmogConfig { storage_layout: "single_drive".into(), archive_enabled: false, ..Default::default() };
        assert_eq!(staging.storage_mode(), "staging_only");

        let custom_on = OmogConfig { storage_layout: "custom".into(), archive_enabled: true, ..Default::default() };
        assert_eq!(custom_on.storage_mode(), "two_tier");

        let custom_off = OmogConfig { storage_layout: "custom".into(), archive_enabled: false, ..Default::default() };
        assert_eq!(custom_off.storage_mode(), "staging_only");
    }

    #[test]
    fn structured_trackers_backwards_compat_validation_and_persistence() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");

        // Legacy config with only default_trackers
        let legacy: OmogConfig = toml::from_str(r#"default_trackers = ["udp://tracker.opentrackr.org:1337/announce", "wss://custom.example/announce"]"#).unwrap();
        let resolved = legacy.resolved_trackers();
        assert!(resolved.iter().any(|t| t.url == "udp://tracker.opentrackr.org:1337/announce" && t.enabled && t.builtin));
        assert!(resolved.iter().any(|t| t.url == "udp://open.stealth.si:80/announce" && !t.enabled && t.builtin));
        assert!(resolved.iter().any(|t| t.url == "wss://custom.example/announce" && t.enabled && !t.builtin));
        assert_eq!(legacy.active_trackers().len(), 2);

        // Structured trackers save & load
        let mut cfg = OmogConfig::default();
        let mut entries = default_tracker_entries();
        entries[0].enabled = false;
        entries.push(TrackerEntry {
            url: "https://my.tracker.test/announce".into(),
            name: Some("My Tracker".into()),
            enabled: true,
            builtin: false,
        });
        cfg.trackers = normalize_tracker_entries(&entries).unwrap();
        cfg.default_trackers = cfg.active_trackers();
        cfg.save(Some(&path)).unwrap();

        let loaded = OmogConfig::load(Some(&path)).unwrap();
        assert_eq!(loaded.trackers.len(), entries.len());
        assert!(!loaded.active_trackers().contains(&entries[0].url));
        assert!(loaded.active_trackers().contains(&"https://my.tracker.test/announce".to_string()));

        // Reject invalid scheme
        assert!(normalize_tracker_entries(&[TrackerEntry {
            url: "ftp://bad.example/announce".into(),
            name: None,
            enabled: true,
            builtin: false,
        }]).is_err());
    }

    #[test]
    fn custom_news_feeds_and_overrides_validate_and_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");

        let mut cfg = OmogConfig::default();
        cfg.news_feed_overrides.insert("hf-blog".into(), false);
        cfg.custom_news_feeds = normalize_custom_news_feeds(&[CustomNewsFeed {
            id: String::new(),
            name: "Local Lab Blog".into(),
            url: "https://lab.example.org/rss.xml".into(),
            kind: "models".into(),
            format: "rss".into(),
            enabled: true,
            poll_interval_minutes: 30,
        }]).unwrap();
        assert_eq!(cfg.custom_news_feeds[0].id, "custom-local-lab-blog");
        cfg.save(Some(&path)).unwrap();

        let loaded = OmogConfig::load(Some(&path)).unwrap();
        assert_eq!(loaded.news_feed_overrides.get("hf-blog"), Some(&false));
        assert_eq!(loaded.custom_news_feeds.len(), 1);
        assert_eq!(loaded.custom_news_feeds[0].name, "Local Lab Blog");

        // Reject bad URL and bad category
        assert!(normalize_custom_news_feeds(&[CustomNewsFeed {
            id: String::new(),
            name: "Bad".into(),
            url: "ftp://example.org/feed.xml".into(),
            kind: "models".into(),
            format: "rss".into(),
            enabled: true,
            poll_interval_minutes: 60,
        }]).is_err());
        assert!(normalize_custom_news_feeds(&[CustomNewsFeed {
            id: String::new(),
            name: "Bad".into(),
            url: "https://example.org/feed.xml".into(),
            kind: "sports".into(),
            format: "rss".into(),
            enabled: true,
            poll_interval_minutes: 60,
        }]).is_err());
    }
}

#[cfg(test)]
mod datasets_dir_tests {
    use super::*;

    #[test]
    fn legacy_config_without_datasets_keys_defaults_beside_models_and_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "weights_library_dir = \"/mnt/Expansion/Models\"\nseparate_tools_dir = true\ntools_library_dir = \"/mnt/Expansion/AI-Tools\"\n",
        )
        .unwrap();
        let cfg = OmogConfig::load(Some(&path)).unwrap();
        assert!(!cfg.separate_datasets_dir);
        assert_eq!(cfg.datasets_library_dir, PathBuf::from("/mnt/Expansion/Datasets"));
        assert_eq!(cfg.effective_datasets_dir(), PathBuf::from("/mnt/Expansion/Models"));
        // Existing keys still load unchanged.
        assert!(cfg.separate_tools_dir);
        assert_eq!(cfg.tools_library_dir, PathBuf::from("/mnt/Expansion/AI-Tools"));
    }

    #[test]
    fn minimal_legacy_config_still_deserializes() {
        let cfg: OmogConfig = toml::from_str("vetting_enabled = true\n").unwrap();
        assert!(!cfg.separate_datasets_dir);
    }

    #[test]
    fn datasets_dir_used_only_when_separate_enabled_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let ds = dir.path().join("MyDatasets");
        let mut cfg = OmogConfig {
            weights_library_dir: dir.path().join("Models"),
            separate_datasets_dir: true,
            datasets_library_dir: ds.clone(),
            ..Default::default()
        };
        assert_eq!(cfg.effective_datasets_dir(), ds);
        cfg.save(Some(&path)).unwrap();
        let loaded = OmogConfig::load(Some(&path)).unwrap();
        assert!(loaded.separate_datasets_dir);
        assert_eq!(loaded.datasets_library_dir, ds);
        cfg.separate_datasets_dir = false;
        assert_eq!(cfg.effective_datasets_dir(), dir.path().join("Models"));
    }
}
