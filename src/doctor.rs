use crate::config::OmogConfig;
use crate::theme::ThemePalette;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathCheck {
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub is_dir: bool,
    pub access: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub version: String,
    pub ok: bool,
    pub bind_addrs: Vec<String>,
    pub bind_addrs_safe: bool,
    pub theme_name: String,
    pub theme_source: String,
    pub theme_mode: String,
    pub rig_vram_gb: f32,
    pub paths: Vec<PathCheck>,
    pub warnings: Vec<String>,
}

fn check_dir_ro(name: &str, path: &Path, access: &str) -> PathCheck {
    let meta = std::fs::metadata(path);
    let (exists, is_dir) = match meta {
        Ok(m) => (true, m.is_dir()),
        Err(_) => (false, false),
    };
    PathCheck {
        name: name.to_string(),
        path: path.display().to_string(),
        exists,
        is_dir,
        access: access.to_string(),
    }
}

/// Read-only health check: never writes to /mnt/Expansion/Models or /mnt/Expansion/AI-Tools.
pub fn run_doctor(cfg: &OmogConfig) -> DoctorReport {
    let bind_addrs_safe = cfg.validate().is_ok();
    let palette = ThemePalette::load_for_mode(&cfg.default_theme_mode, &cfg.omarchy_theme_dir);
    let paths = vec![
        check_dir_ro("staging_dir", &cfg.staging_dir, "rw-expected"),
        check_dir_ro("quarantine_dir", &cfg.quarantine_dir, "rw-expected"),
        check_dir_ro("state_dir", &cfg.state_dir, "rw-expected"),
        check_dir_ro("weights_library_dir", &cfg.weights_library_dir, "read-only-check"),
        check_dir_ro("tools_library_dir", &cfg.tools_library_dir, "read-only-check"),
    ];
    let mut warnings = Vec::new();
    if !bind_addrs_safe {
        warnings.push("bind_addrs failed safety validation (must not use 0.0.0.0)".into());
    }
    for p in &paths {
        if !p.exists || !p.is_dir {
            warnings.push(format!("missing directory {}: {}", p.name, p.path));
        }
    }
    let ok = bind_addrs_safe && paths.iter().all(|p| p.exists && p.is_dir);
    DoctorReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        ok,
        bind_addrs: cfg.bind_addrs.clone(),
        bind_addrs_safe,
        theme_name: palette.name,
        theme_source: palette.source,
        theme_mode: palette.mode,
        rig_vram_gb: cfg.rig_vram_gb,
        paths,
        warnings,
    }
}
