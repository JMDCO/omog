use crate::adapters::seed_offline_catalog;
use crate::config::OmogConfig;
use crate::daemon::{AppState, bind_listener_freebind, build_router, serve_daemon};
use crate::db::Database;
use crate::doctor::run_doctor;
use crate::error::{OmogError, Result};
use crate::mcp::serve_stdio;
use crate::tui::run_tui;
use crate::verify::verify_path;
use clap::{Parser, Subcommand};
use serde::Serialize;
use serde_json::json;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

#[derive(Debug, Parser)]
#[command(name = "omog", version, about = "Open-source AI weights & curated tools P2P client and hub")]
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
    /// List latest drops (weights and/or tools)
    Drops {
        #[arg(long, default_value = "all")]
        asset_type: String,
    },
    /// Search local catalog
    Search {
        query: String,
        #[arg(long, default_value = "all")]
        asset_type: String,
    },
    /// Inspect an asset and its Quant Matrix variants
    Inspect {
        id: String,
    },
    /// Manage the Agent Approval Queue
    Queue {
        #[command(subcommand)]
        action: QueueAction,
    },
    /// Verify a local file or directory (NTFS safety, O_NOFOLLOW, SHA-256, GGUF/SafeTensors/tool headers)
    Verify {
        path: PathBuf,
        #[arg(long, default_value = "weight")]
        asset_type: String,
    },
    /// List verified local library entries
    Library {
        #[arg(long, default_value = "all")]
        asset_type: String,
    },
    /// Run the HTTP REST + SSE + Web UI daemon
    Daemon,
    /// Launch the keyboard-first ratatui TUI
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
    let cfg = OmogConfig::load(cli.config.as_deref())?;

    // `doctor` and `verify` are strictly read-only and do not require creating/opening the state DB.
    if let Commands::Doctor = cli.command {
        let rep = run_doctor(&cfg);
        emit(&cli, &rep)?;
        return Ok(());
    }
    if let Commands::Verify { ref path, ref asset_type } = cli.command {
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
        Commands::Drops { ref asset_type } => {
            let items = db.list_catalog(Some(asset_type), None)?;
            emit_list(&cli, &items)?;
        }
        Commands::Search { ref query, ref asset_type } => {
            let items = db.list_catalog(Some(asset_type), Some(query))?;
            emit_list(&cli, &items)?;
        }
        Commands::Inspect { ref id } => {
            let view = db.inspect_item(id)?;
            emit(&cli, &view)?;
        }
        Commands::Queue { ref action } => match action {
            QueueAction::List => {
                let items = db.list_queue()?;
                emit_list(&cli, &items)?;
            }
            QueueAction::Stage { agent_id, variant_id, reason, auto_approve } => {
                if cli.dry_run {
                    let v = db.get_variant(variant_id)?;
                    if *auto_approve && v.terms_gated {
                        return Err(OmogError::TermsGated(v.id));
                    }
                    emit(&cli, &json!({ "dry_run": true, "would_stage": variant_id, "terms_gated": v.terms_gated }))?;
                } else {
                    let item = db.stage_queue_request(agent_id, reason, variant_id, cfg.rig_vram_gb, *auto_approve)?;
                    emit(&cli, &item)?;
                }
            }
            QueueAction::Approve { req_id } => {
                if cli.dry_run {
                    emit(&cli, &json!({ "dry_run": true, "would_approve": req_id }))?;
                } else {
                    let item = db.set_queue_status(req_id, "approved")?;
                    emit(&cli, &item)?;
                }
            }
            QueueAction::Reject { req_id } => {
                if cli.dry_run {
                    emit(&cli, &json!({ "dry_run": true, "would_reject": req_id }))?;
                } else {
                    let item = db.set_queue_status(req_id, "rejected")?;
                    emit(&cli, &item)?;
                }
            }
        },
        Commands::Library { ref asset_type } => {
            let items = db.list_library(Some(asset_type))?;
            emit_list(&cli, &items)?;
        }
        Commands::Daemon => {
            serve_daemon(cfg, db).await?;
        }
        Commands::Tui => {
            run_tui(&cfg, &db)?;
        }
        Commands::Mcp { http } => {
            if let Some(addr) = http {
                let listener = bind_listener_freebind(addr)?;
                let (events_tx, _) = broadcast::channel(16);
                let app = build_router(AppState { cfg: Arc::new(cfg), db, events_tx });
                axum::serve(listener, app).await?;
            } else {
                serve_stdio(cfg, db).await?;
            }
        }
        Commands::Doctor | Commands::Verify { .. } => unreachable!(),
    }
    Ok(())
}
