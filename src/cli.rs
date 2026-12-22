use crate::adapters::{seed_offline_catalog, sync_live_adapters};
use crate::config::{OmogConfig, validate_vetting_override};
use crate::daemon::{
    AppState, bind_listener_freebind, build_router, compute_bar_status, serve_daemon,
};
use crate::db::{Database, SeedRule};
use crate::doctor::run_doctor;
use crate::error::{OmogError, Result};
use crate::mcp::serve_stdio;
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
        /// Adapter name: all | nostrface | openface | bitface | huggingface | github_releases | github_tools | tools | aur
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

pub async fn run_cli(cli: Cli) -> Result<()> {
    let mut cfg = OmogConfig::load(cli.config.as_deref())?;

    if let Commands::Doctor = cli.command {
        let rep = run_doctor(&cfg);
        emit(&cli, &rep)?;
        return Ok(());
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
        return Ok(());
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
        Commands::Status { bar } => {
            let val = compute_bar_status(&cfg, &db);
            if bar {
                println!("{}", serde_json::to_string(&val)?);
            } else {
                emit(&cli, &val)?;
            }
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
                emit_list(&cli, &items)?;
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
                serve_stdio(cfg, db).await?;
            }
        }
        Commands::Doctor | Commands::Verify { .. } => unreachable!(),
    }

    Ok(())
}
