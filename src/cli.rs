use crate::adapters::{seed_offline_catalog, sync_live_adapters};
use crate::config::{OmogConfig, validate_vetting_override};
use crate::daemon::{
    AppState, bind_listener_freebind, build_router, compute_bar_status, serve_daemon,
};
use crate::db::{Database, SeedRule};
use crate::doctor::run_doctor;
use crate::error::{OmogError, Result};

use crate::tui::run_setup_wizard_tui;
use crate::verify::verify_path;
use clap::{Parser, Subcommand};
use serde::Serialize;
use serde_json::json;
use std::net::SocketAddr;
use std::path::PathBuf;
use tokio::sync::broadcast;

#[derive(Debug, Parser)]
#[command(
    name = "omog",
    version,
    about = "Open-source AI weights, datasets & curated tools P2P client and hub"
)]
pub struct Cli {
    /// Path to config.toml (defaults to ~/.config/omog/config.toml)
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,

    /// Output machine-readable JSON
    #[arg(long, global = true)]
    pub json: bool,

    /// Output newline-delimited JSON (NDJSON)
    #[arg(long, global = true)]
    pub ndjson: bool,

    /// Dry-run mode (plan without mutating state)
    #[arg(long, global = true)]
    pub dry_run: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// List latest drops (models, datasets, and/or tools)
    Drops {
        #[arg(long, default_value = "all")]
        item_type: String,
        #[arg(long, default_value = "vetted")]
        vetting: String,
    },
    /// Search local catalog
    Search {
        query: String,
        #[arg(long, default_value = "all")]
        item_type: String,
        #[arg(long, default_value = "vetted")]
        vetting: String,
    },
    /// Inspect an asset and its Quant Matrix variants
    Inspect { id: String },
    /// Live read-only catalog/index metadata sync (zero file/torrent downloads)
    Sync {
        /// Adapter name: all | nostrface | openface | bitface | huggingface | pirateface | modelscope | swarmfinder | github_releases | github_tools | tools | aur
        #[arg(long)]
        adapter: Option<String>,
    },
    /// Status summary (use --bar for Waybar / Omarchy shell bar single-line JSON)
    Status {
        #[arg(long)]
        bar: bool,
    },
    /// Flexible 4-Step First-Run Setup Wizard (interactive TUI or non-interactive flags)
    #[command(alias = "init")]
    Setup {
        #[arg(long)]
        non_interactive: bool,
        #[arg(long, default_value = "two_tier")]
        layout: String,
        #[arg(long)]
        no_archive: bool,
        #[arg(long)]
        vetting: Option<bool>,
        /// Required when passing --vetting=false (must be exact phrase "DISABLE VETTING")
        #[arg(long)]
        confirm_disable_vetting: Option<String>,
        #[arg(long)]
        give_back: bool,
        #[arg(long, default_value_t = 3.0)]
        give_back_ratio: f64,
        #[arg(long, default_value_t = 500)]
        give_back_cap_gb: u64,
    },
    /// Manage the Agent Approval Queue
    Queue {
        #[command(subcommand)]
        action: QueueAction,
    },
    /// Inspect or clean up quarantined items
    Quarantine {
        #[command(subcommand)]
        action: QuarantineAction,
    },
    /// Verify a local file or directory (5-check malicious-code & integrity gate)
    Verify {
        path: PathBuf,
        #[arg(long, default_value = "model")]
        asset_type: String,
    },
    /// List local library entries
    Library {
        #[arg(long, default_value = "all")]
        item_type: String,
        #[arg(long, default_value = "vetted")]
        vetting: String,
    },
    /// Run the HTTP REST + SSE + Web UI daemon
    Daemon {
        /// Use offline MockEngine instead of live librqbit BitTorrent engine (for isolated testing)
        #[arg(long)]
        mock_engine: bool,
    },
    /// Launch the keyboard-first multi-pane ratatui TUI
    Tui,
    /// Run read-only environment, storage, bind-address, and Omarchy theme checks
    Doctor,
    /// Run the MCP server over stdio (default) or localhost HTTP (--http <addr>)
    Mcp {
        #[arg(long)]
        http: Option<SocketAddr>,
    },
}

#[derive(Debug, Subcommand)]
pub enum QueueAction {
    List,
    Stage {
        #[arg(long)]
        agent_id: String,
        #[arg(long)]
        variant_id: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        auto_approve: bool,
    },
    Approve { req_id: String },
    Reject { req_id: String },
}

#[derive(Debug, Subcommand)]
pub enum QuarantineAction {
    List,
    Show { transfer_id: String },
    Delete { transfer_id: String },
}


fn wants_json(cli: &Cli) -> bool {
    cli.json || cli.ndjson
}

fn flush_stdout() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

fn use_color() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && std::env::var("TERM").map(|t| t != "dumb").unwrap_or(true)
}

fn paint(text: &str, code: &str, color: bool) -> String {
    if color {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Human-readable `omog doctor` report (default output; `--json` prints the structured report).
pub fn format_doctor_human(rep: &crate::doctor::DoctorReport, color: bool) -> String {
    let mut out = String::new();
    out.push_str(&paint("Omog doctor", "1", color));
    out.push('\n');
    let width = rep.checks.iter().map(|c| c.name.len()).max().unwrap_or(0);
    for c in &rep.checks {
        let tag = if c.ok {
            paint("[PASS]", "1;32", color)
        } else {
            paint("[FAIL]", "1;31", color)
        };
        let detail = if c.ok {
            c.detail.clone()
        } else {
            format!("{}  (missing or invalid)", c.detail)
        };
        out.push_str(&format!("  {tag}  {:<width$}  {detail}\n", c.name));
    }
    out.push('\n');
    out.push_str(&format!(
        "  Storage layout: {}   Vetting: {}   Give-Back: {}\n",
        rep.storage_layout,
        if rep.vetting_enabled { "ON" } else { "OFF" },
        if rep.give_back_enabled { "ON" } else { "OFF" },
    ));
    let failed = rep.checks.iter().filter(|c| !c.ok).count();
    if rep.ok {
        out.push_str(&format!(
            "\n  {}  All {} checks passed.\n",
            paint("RESULT: OK", "1;32", color),
            rep.checks.len()
        ));
    } else {
        out.push_str(&format!(
            "\n  {}  {failed} of {} checks failed.\n",
            paint("RESULT: NOT OK", "1;31", color),
            rep.checks.len()
        ));
        if rep.checks.iter().any(|c| !c.ok && c.name.ends_with("_dir")) {
            out.push_str(
                "  Hint: run `omog setup` to create these folders, or start `omog daemon`\n        (it creates its folders automatically on first start).\n",
            );
        }
    }
    out
}

/// Read-only `omog status`: never creates the state directory or `omog.db`.
async fn run_status(cli: &Cli, cfg: &OmogConfig, bar: bool) -> Result<()> {
    let db_path = cfg.db_path();
    let initialized = db_path.is_file();
    // Missing DB (fresh machine): read from an empty in-memory database instead of creating one.
    let db = if initialized {
        Database::open(&db_path)?
    } else {
        Database::open_in_memory()?
    };
    let val = compute_bar_status(cfg, &db);
    if bar {
        // Waybar / Omarchy shell bar: compact single-line JSON, unchanged.
        println!("{}", serde_json::to_string(&val)?);
    } else if wants_json(cli) {
        emit(cli, &val)?;
    } else {
        let daemon = probe_daemon(cfg).await;
        print!(
            "{}",
            format_status_human(cfg, &db, &val, initialized, daemon.as_ref(), use_color())
        );
    }
    flush_stdout();
    Ok(())
}

/// `Some(version)` when an Omog daemon answers `/v1/health` on a configured bind address.
async fn probe_daemon(cfg: &OmogConfig) -> Option<Option<String>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(800))
        .no_proxy()
        .build()
        .ok()?;
    for raw in &cfg.bind_addrs {
        let Ok(addr) = raw.parse::<SocketAddr>() else {
            continue;
        };
        let host = match addr.ip() {
            std::net::IpAddr::V4(ip) if ip.is_unspecified() => "127.0.0.1".to_string(),
            std::net::IpAddr::V6(ip) if ip.is_unspecified() => "[::1]".to_string(),
            std::net::IpAddr::V6(ip) => format!("[{ip}]"),
            ip => ip.to_string(),
        };
        let url = format!("http://{host}:{}/v1/health", addr.port());
        if let Ok(resp) = client.get(&url).send().await
            && resp.status().is_success()
            && let Ok(body) = resp.json::<serde_json::Value>().await
            && body.get("ok").and_then(|v| v.as_bool()) == Some(true)
        {
            return Some(
                body.get("version")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            );
        }
    }
    None
}

/// Human-readable `omog status` summary.
pub fn format_status_human(
    cfg: &OmogConfig,
    db: &Database,
    bar: &serde_json::Value,
    initialized: bool,
    daemon: Option<&Option<String>>,
    color: bool,
) -> String {
    let transfers = db.list_transfers().unwrap_or_default();
    let queue = db.list_queue().unwrap_or_default();
    let library = db
        .list_library_filtered(Some("all"), Some("all"))
        .unwrap_or_default();
    let count = |stage: &str| transfers.iter().filter(|t| t.stage == stage).count();
    let pending = queue.iter().filter(|q| q.status == "pending").count();
    let lib_count = |kind: &str| library.iter().filter(|l| l.item_type == kind).count();

    let label = |l: &str| format!("  {:<12}", l);
    let mut out = String::new();
    out.push_str(&paint("Omog status", "1", color));
    out.push('\n');

    let daemon_line = match daemon {
        Some(Some(v)) => format!(
            "{}  v{v} on {}",
            paint("running", "1;32", color),
            cfg.bind_addrs.join(", ")
        ),
        Some(None) => format!(
            "{}  on {}",
            paint("running", "1;32", color),
            cfg.bind_addrs.join(", ")
        ),
        None => format!(
            "{}  (nothing answering on {})",
            paint("not running", "1;33", color),
            cfg.bind_addrs.join(", ")
        ),
    };
    out.push_str(&format!("{}{daemon_line}\n", label("Daemon")));

    let db_line = if initialized {
        cfg.db_path().display().to_string()
    } else {
        format!(
            "{}  ({} does not exist yet; run `omog daemon` or `omog setup`)",
            paint("not initialized", "1;33", color),
            cfg.db_path().display()
        )
    };
    out.push_str(&format!("{}{db_line}\n", label("Database")));

    let summary = bar.get("text").and_then(|v| v.as_str()).unwrap_or("[omog]");
    out.push_str(&format!("{}{summary}\n", label("Summary")));

    out.push_str(&format!(
        "{}{} total  |  {} downloading  |  {} seeding  |  {} quarantined  |  {} complete\n",
        label("Transfers"),
        transfers.len(),
        count("downloading"),
        count("seeding"),
        count("quarantined"),
        count("complete"),
    ));
    out.push_str(&format!(
        "{}{pending} pending agent request(s)\n",
        label("Queue"),
    ));
    out.push_str(&format!(
        "{}{} items  |  {} models  |  {} datasets  |  {} tools\n",
        label("Library"),
        library.len(),
        lib_count("model"),
        lib_count("dataset"),
        lib_count("tool"),
    ));
    out.push_str(&format!(
        "{}Vetting {}   Give-Back {}\n",
        label("Settings"),
        if cfg.vetting_enabled { "ON" } else { "OFF" },
        if cfg.give_back_enabled {
            "ON"
        } else {
            "OFF (opt-in)"
        },
    ));
    out.push_str(&format!("{}{}\n", label("Staging"), cfg.staging_dir.display()));
    out.push_str(&format!(
        "{}{}\n",
        label("Archive"),
        if cfg.archive_enabled {
            cfg.weights_library_dir.display().to_string()
        } else {
            "disabled (staging only)".to_string()
        }
    ));
    out
}


fn emit<T: Serialize>(cli: &Cli, val: &T) -> Result<()> {
    if cli.ndjson {
        println!("{}", serde_json::to_string(val)?);
    } else {
        println!("{}", serde_json::to_string_pretty(val)?);
    }
    Ok(())
}

fn emit_list<T: Serialize>(cli: &Cli, items: &[T]) -> Result<()> {
    if cli.ndjson {
        for item in items {
            println!("{}", serde_json::to_string(item)?);
        }
    } else {
        println!("{}", serde_json::to_string_pretty(items)?);
    }
    Ok(())
}

/// Runs the CLI and returns the process exit code (normally 0; doctor returns 1 when unhealthy).
pub async fn run_cli(cli: Cli) -> Result<i32> {
    let mut cfg = OmogConfig::load(cli.config.as_deref())?;

    if let Commands::Doctor = cli.command {
        let rep = run_doctor(&cfg);
        if wants_json(&cli) {
            emit(&cli, &rep)?;
        } else {
            print!("{}", format_doctor_human(&rep, use_color()));
        }
        flush_stdout();
        // Exit 1 when any check fails so scripts can rely on the exit code alone.
        // The report itself already explains what failed, so no extra "error:" line is printed.
        return Ok(if rep.ok {
            crate::error::exit_code::OK
        } else {
            crate::error::exit_code::GENERAL
        });
    }
    if let Commands::Verify {
        ref path,
        ref asset_type,
    } = cli.command
    {
        let rep = verify_path(path, asset_type, None, None)?;
        emit(&cli, &rep)?;
        if !rep.passed {
            return Err(OmogError::VerifyFailed(rep.errors.join("; ")));
        }
        return Ok(crate::error::exit_code::OK);
    }

    if let Commands::Status { bar } = cli.command {
        return run_status(&cli, &cfg, bar)
            .await
            .map(|()| crate::error::exit_code::OK);
    }

    let db = Database::open(&cfg.db_path())?;
    let _ = seed_offline_catalog(&db)?;

    match cli.command {
        Commands::Drops {
            ref item_type,
            ref vetting,
        } => {
            let items = db.list_catalog_filtered(Some(item_type), None, Some(crate::db::normalize_vetting_filter(Some(vetting))))?;
            emit_list(&cli, &items)?;
        }
        Commands::Search {
            ref query,
            ref item_type,
            ref vetting,
        } => {
            let items = db.list_catalog_filtered(Some(item_type), Some(query), Some(crate::db::normalize_vetting_filter(Some(vetting))))?;
            emit_list(&cli, &items)?;
        }
        Commands::Inspect { ref id } => {
            let view = db.inspect_item(id)?;
            emit(&cli, &view)?;
        }
        Commands::Sync { ref adapter } => {
            let summaries = sync_live_adapters(&db, adapter.as_deref()).await?;
            emit(&cli, &json!({ "summaries": summaries }))?;
        }

        Commands::Setup {
            non_interactive,
            ref layout,
            no_archive,
            vetting,
            ref confirm_disable_vetting,
            give_back,
            give_back_ratio,
            give_back_cap_gb,
        } => {
            if non_interactive {
                let vet_on = vetting.unwrap_or(true);
                validate_vetting_override(vet_on, confirm_disable_vetting.as_deref())?;
                cfg.storage_layout = layout.clone();
                cfg.archive_enabled = !no_archive;
                cfg.vetting_enabled = vet_on;
                cfg.give_back_enabled = give_back;
                cfg.give_back_max_ratio = give_back_ratio;
                cfg.give_back_disk_cap_gb = give_back_cap_gb;
                cfg.setup_completed = true;
                cfg.validate()?;
                if !cli.dry_run {
                    let path = cfg.save(cli.config.as_deref())?;
                    db.upsert_seed_rule(&SeedRule {
                        id: "give-back-endangered".into(),
                        name: "Give-Back Endangered Swarms (<5 seeds)".into(),
                        rare_seed_threshold: 5,
                        max_ratio: give_back_ratio,
                        nvme_quota_gb: give_back_cap_gb,
                        enabled: give_back,
                    })?;
                    emit(&cli, &json!({ "saved": true, "config_path": path, "config": cfg }))?;
                } else {
                    emit(&cli, &json!({ "dry_run": true, "config": cfg }))?;
                }
            } else {
                let saved = run_setup_wizard_tui(&mut cfg, &db)?;
                if saved && !cli.dry_run {
                    let path = cfg.save(cli.config.as_deref())?;
                    emit(&cli, &json!({ "saved": true, "config_path": path }))?;
                }
            }
        }
        Commands::Queue { ref action } => match action {
            QueueAction::List => {
                let items = db.list_queue()?;
                if wants_json(&cli) {
                    emit(&cli, &serde_json::json!({
                        "agent_queue_auto_approve": cfg.agent_queue_auto_approve,
                        "yolo_mode": if cfg.agent_queue_auto_approve { "ON" } else { "OFF" },
                        "queue": items,
                    }))?;
                } else {
                    println!(
                        "YOLO Mode (auto-approve agent downloads): {}",
                        if cfg.agent_queue_auto_approve { "ON" } else { "OFF" }
                    );
                    emit_list(&cli, &items)?;
                }
            }
            QueueAction::Stage {
                agent_id,
                variant_id,
                reason,
                auto_approve,
            } => {
                if cli.dry_run {
                    emit(
                        &cli,
                        &json!({ "dry_run": true, "agent_id": agent_id, "variant_id": variant_id }),
                    )?;
                } else {
                    let req = db.stage_queue_request(
                        agent_id,
                        variant_id,
                        reason,
                        cfg.rig_vram_gb,
                        *auto_approve,
                    )?;
                    let mut req = req;
                    if cfg.agent_queue_auto_approve && req.status == "pending" {
                        db.mark_queue_yolo_requested(&req.req_id)?;
                        req = db.get_queue_item(&req.req_id)?;
                    }
                    emit(&cli, &req)?;
                }
            }
            QueueAction::Approve { req_id } => {
                let item = db.set_queue_status(req_id, "approved")?;
                emit(&cli, &item)?;
            }
            QueueAction::Reject { req_id } => {
                let item = db.set_queue_status(req_id, "rejected")?;
                emit(&cli, &item)?;
            }
        },
        Commands::Quarantine { ref action } => match action {
            QuarantineAction::List => {
                let reps = db.list_quarantine_reports()?;
                emit_list(&cli, &reps)?;
            }
            QuarantineAction::Show { transfer_id } => {
                let rep = db.get_quarantine_report(transfer_id)?;
                emit(&cli, &rep)?;
            }
            QuarantineAction::Delete { transfer_id } => {
                let deleted = db.delete_quarantine_report(transfer_id)?;
                emit(&cli, &json!({ "deleted": deleted, "transfer_id": transfer_id }))?;
            }
        },
        Commands::Library {
            ref item_type,
            ref vetting,
        } => {
            let entries = db.list_library_filtered(Some(item_type), Some(crate::db::normalize_vetting_filter(Some(vetting))))?;
            emit_list(&cli, &entries)?;
        }
        Commands::Daemon { mock_engine } => {
            serve_daemon(
                cfg,
                db,
                cli.config.clone().unwrap_or_else(OmogConfig::default_config_path),
                mock_engine,
            )
            .await?;
            crate::updater::finish_restart().await?;
        }
        Commands::Tui => {
            crate::tui::run_tui_with_config_path(&cfg, &db, cli.config.as_deref())?;
        }
        Commands::Mcp { http } => {
            if let Some(addr) = http {
                if addr.ip().is_unspecified() {
                    return Err(OmogError::InvalidConfig(format!(
                        "refusing to bind MCP HTTP to unspecified address {addr}"
                    )));
                }
                let (tx, _) = broadcast::channel(32);
                let app = build_router(AppState::new(cfg, db, tx));
                let listener = bind_listener_freebind(addr)?;
                axum::serve(listener, app).await?;
            } else {
                crate::mcp::serve_stdio_with_config_path(
                    cfg,
                    db,
                    Some(cli.config.clone().unwrap_or_else(OmogConfig::default_config_path)),
                )
                .await?;
            }
        }
        Commands::Doctor | Commands::Verify { .. } | Commands::Status { .. } => unreachable!(),
    }

    Ok(crate::error::exit_code::OK)
}
