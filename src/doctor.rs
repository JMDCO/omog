use crate::config::OmogConfig;
use crate::theme::ThemePalette;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DoctorCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub storage_layout: String,
    pub vetting_enabled: bool,
    pub give_back_enabled: bool,
    pub checks: Vec<DoctorCheck>,
}

pub fn run_doctor(cfg: &OmogConfig) -> DoctorReport {
    let mut checks = Vec::new();

    let bind_ok = cfg.validate().is_ok();
    checks.push(DoctorCheck {
        name: "bind_addrs".into(),
        ok: bind_ok,
        detail: format!("configured: {:?} (0.0.0.0 forbidden)", cfg.bind_addrs),
    });

    checks.push(DoctorCheck {
        name: "staging_dir".into(),
        ok: cfg.staging_dir.exists(),
        detail: format!("{}", cfg.staging_dir.display()),
    });

    checks.push(DoctorCheck {
        name: "quarantine_dir".into(),
        ok: cfg.quarantine_dir.exists(),
        detail: format!("{}", cfg.quarantine_dir.display()),
    });

    checks.push(DoctorCheck {
        name: "state_dir".into(),
        ok: cfg.state_dir.exists(),
        detail: format!("{}", cfg.state_dir.display()),
    });

    if cfg.archive_enabled {
        checks.push(DoctorCheck {
            name: "weights_library_dir".into(),
            ok: cfg.weights_library_dir.exists(),
            detail: format!("{} (read-only check)", cfg.weights_library_dir.display()),
        });
        checks.push(DoctorCheck {
            name: "tools_library_dir".into(),
            ok: cfg.effective_tools_dir().exists(),
            detail: format!("{} (read-only check)", cfg.effective_tools_dir().display()),
        });
        if cfg.separate_datasets_dir {
            checks.push(DoctorCheck {
                name: "datasets_library_dir".into(),
                ok: cfg.datasets_library_dir.exists(),
                detail: format!("{} (read-only check)", cfg.datasets_library_dir.display()),
            });
        }
    }

    let palette = ThemePalette::load_for_mode(&cfg.default_theme_mode, &cfg.omarchy_theme_dir);
    checks.push(DoctorCheck {
        name: "omarchy_theme".into(),
        ok: true,
        detail: format!("active={} source={}", palette.name, palette.source),
    });

    checks.push(DoctorCheck {
        name: "vetting_gate".into(),
        ok: true,
        detail: if cfg.vetting_enabled {
            "ON (default) — 5-check malicious-code & integrity scan active".into()
        } else {
            "OFF (override active) — promoted/seeded items automatically tagged unvetted".into()
        },
    });

    checks.push(DoctorCheck {
        name: "give_back_seeding".into(),
        ok: true,
        detail: if cfg.give_back_enabled {
            format!(
                "ON (opt-in) — ratio {:.1} · cap {} GB · <{} seeds",
                cfg.give_back_max_ratio, cfg.give_back_disk_cap_gb, cfg.give_back_rare_threshold
            )
        } else {
            "OFF (opt-in default)".into()
        },
    });

    let ok = checks.iter().all(|c| c.ok);
    DoctorReport {
        ok,
        storage_layout: cfg.storage_layout.clone(),
        vetting_enabled: cfg.vetting_enabled,
        give_back_enabled: cfg.give_back_enabled,
        checks,
    }
}
