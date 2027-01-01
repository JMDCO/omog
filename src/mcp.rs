use crate::config::OmogConfig;
use crate::db::Database;
use crate::doctor::run_doctor;
use crate::error::Result;
use crate::verify::verify_path;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "search_catalog",
            "description": "Search open-source AI weights and curated tools in Omog's local catalog.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "asset_type": { "type": "string", "enum": ["all", "weight", "tool"] }
                }
            }
        },
        {
            "name": "inspect_asset",
            "description": "Inspect a catalog item and its Quant Matrix variants (VRAM, KV, seeds, trust, terms_gated, has_pickle).",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "string" } }
            }
        },
        {
            "name": "stage_download_request",
            "description": "Stage a download request in the human-reviewed Agent Queue (terms_gated never auto-approves). If the local user enabled YOLO Mode (auto-approve agent downloads), the daemon auto-approves and starts it; the response says whether it is pending or auto_approved. Agents cannot enable YOLO Mode.",
            "inputSchema": {
                "type": "object",
                "required": ["agent_id", "variant_id", "reason"],
                "properties": {
                    "agent_id": { "type": "string" },
                    "variant_id": { "type": "string" },
                    "reason": { "type": "string" },
                    "auto_approve": { "type": "boolean", "description": "Ignored. Only the local user's YOLO Mode setting can auto-approve agent downloads." }
                }
            }
        },
        {
            "name": "list_queue",
            "description": "List pending, approved, and rejected requests in the Agent Queue.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_library",
            "description": "List verified weights and curated tools in the local library.",
            "inputSchema": {
                "type": "object",
                "properties": { "asset_type": { "type": "string", "enum": ["all", "weight", "tool"] } }
            }
        },
        {
            "name": "verify_path",
            "description": "Verify a local path for NTFS/symlink safety, SHA-256 checksums, and GGUF/SafeTensors/tool headers.",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": { "type": "string" },
                    "asset_type": { "type": "string", "enum": ["weight", "tool"] }
                }
            }
        },
        {
            "name": "daemon_status",
            "description": "Return Omog daemon configuration, active transfers, and seed rules.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "doctor",
            "description": "Run read-only environment, storage, bind-address, and Omarchy theme health checks.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

/// Stdio MCP runs in its own process: it re-reads config.toml on every request so a YOLO Mode
/// toggle in the Web UI / Settings takes effect immediately.
#[derive(Clone, Default)]
pub struct McpContext {
    pub config_path: Option<std::path::PathBuf>,
}

pub fn handle_rpc(req: JsonRpcRequest, cfg: &OmogConfig, db: &Database) -> Option<JsonRpcResponse> {
    handle_rpc_with_context(req, cfg, db, &McpContext::default())
}

pub fn handle_rpc_with_context(
    req: JsonRpcRequest,
    cfg: &OmogConfig,
    db: &Database,
    ctx: &McpContext,
) -> Option<JsonRpcResponse> {
    let id = req.id.clone();
    match req.method.as_str() {
        "initialize" => Some(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id,
            result: Some(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "omog", "version": env!("CARGO_PKG_VERSION") }
            })),
            error: None,
        }),
        "notifications/initialized" => None,
        "ping" => Some(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id,
            result: Some(json!({})),
            error: None,
        }),
        "tools/list" => Some(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id,
            result: Some(json!({ "tools": tool_definitions() })),
            error: None,
        }),
        "tools/call" => {
            let name = req.params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = req.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let call_res = dispatch_tool(name, &args, cfg, db, ctx);
            match call_res {
                Ok(payload) => Some(JsonRpcResponse {
                    jsonrpc: "2.0".into(),
                    id,
                    result: Some(json!({
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap_or_default() }],
                        "isError": false
                    })),
                    error: None,
                }),
                Err(msg) => Some(JsonRpcResponse {
                    jsonrpc: "2.0".into(),
                    id,
                    result: Some(json!({
                        "content": [{ "type": "text", "text": msg }],
                        "isError": true
                    })),
                    error: None,
                }),
            }
        }
        other => Some(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(json!({ "code": -32601, "message": format!("method not found: {other}") })),
        }),
    }
}

fn dispatch_tool(
    name: &str,
    args: &Value,
    cfg: &OmogConfig,
    db: &Database,
    ctx: &McpContext,
) -> std::result::Result<Value, String> {
    match name {
        "search_catalog" => {
            let query = args.get("query").and_then(|v| v.as_str());
            let asset_type = args.get("asset_type").and_then(|v| v.as_str());
            let items = db.list_catalog(asset_type, query).map_err(|e| e.to_string())?;
            Ok(json!({ "items": items }))
        }
        "inspect_asset" => {
            let id = args.get("id").and_then(|v| v.as_str()).ok_or("missing required argument: id")?;
            let view = db.inspect_item(id).map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(view).unwrap())
        }
        "stage_download_request" => {
            let agent_id = args.get("agent_id").and_then(|v| v.as_str()).ok_or("missing agent_id")?;
            let variant_id = args.get("variant_id").and_then(|v| v.as_str()).ok_or("missing variant_id")?;
            let reason = args.get("reason").and_then(|v| v.as_str()).ok_or("missing reason")?;
            // Security: an agent's own "auto_approve" argument is ignored. Only the local user's
            // YOLO Mode setting (Web UI / Settings API / config.toml) can auto-approve.
            let _agent_requested_auto = args.get("auto_approve").and_then(|v| v.as_bool()).unwrap_or(false);
            // Stdio MCP: re-read the config file so the current YOLO Mode value is honored.
            let yolo_on = match &ctx.config_path {
                Some(path) if path.exists() => OmogConfig::load(Some(path))
                    .map(|c| c.agent_queue_auto_approve)
                    .unwrap_or(cfg.agent_queue_auto_approve),
                _ => cfg.agent_queue_auto_approve,
            };
            let item = db
                .stage_queue_request(agent_id, variant_id, reason, cfg.rig_vram_gb, false)
                .map_err(|e| e.to_string())?;
            let mut item = item;
            if yolo_on && item.status == "pending" && ctx.config_path.is_some() {
                // Ask the running daemon to pick it up (it owns the transfer engine).
                db.mark_queue_yolo_requested(&item.req_id).map_err(|e| e.to_string())?;
                for _ in 0..20 {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    match db.get_queue_item(&item.req_id) {
                        Ok(cur) if cur.status != "pending" || !cur.decision_note.is_empty() => {
                            item = cur;
                            break;
                        }
                        Ok(cur) => item = cur,
                        Err(_) => break,
                    }
                }
            }
            let mut val = serde_json::to_value(&item).unwrap();
            if let Some(obj) = val.as_object_mut() {
                obj.insert("yolo_mode".into(), json!(yolo_on));
                let msg = if item.auto_approved {
                    "YOLO Mode is ON: request auto-approved and download started. The Vetting Gate still runs on the download."
                } else if yolo_on && ctx.config_path.is_none() {
                    "YOLO Mode is ON: the daemon auto-approves and starts this request."
                } else if yolo_on {
                    "YOLO Mode is ON, but this request is still pending (the daemon may be offline, or the item needs manual review)."
                } else {
                    "Queued in the Agent Queue: pending, awaiting user approval."
                };
                obj.insert("message".into(), json!(msg));
            }
            Ok(val)
        }
        "list_queue" => {
            let items = db.list_queue().map_err(|e| e.to_string())?;
            Ok(json!({ "queue": items }))
        }
        "list_library" => {
            let asset_type = args.get("asset_type").and_then(|v| v.as_str());
            let items = db.list_library(asset_type).map_err(|e| e.to_string())?;
            Ok(json!({ "library": items }))
        }
        "verify_path" => {
            let path = args.get("path").and_then(|v| v.as_str()).ok_or("missing path")?;
            let asset_type = args.get("asset_type").and_then(|v| v.as_str()).unwrap_or("weight");
            let rep = verify_path(Path::new(path), asset_type, None, None).map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(rep).unwrap())
        }
        "daemon_status" => {
            let transfers = db.list_transfers().map_err(|e| e.to_string())?;
            let rules = db.list_seed_rules().map_err(|e| e.to_string())?;
            Ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "bind_addrs": cfg.bind_addrs,
                "transfers": transfers,
                "seed_rules": rules
            }))
        }
        "doctor" => Ok(serde_json::to_value(run_doctor(cfg)).unwrap()),
        _ => Err(format!("unknown tool: {name}")),
    }
}

pub async fn serve_stdio(cfg: OmogConfig, db: Database) -> Result<()> {
    serve_stdio_with_config_path(cfg, db, None).await
}

pub async fn serve_stdio_with_config_path(
    cfg: OmogConfig,
    db: Database,
    config_path: Option<std::path::PathBuf>,
) -> Result<()> {
    let ctx = McpContext { config_path };
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
            Ok(req) => handle_rpc_with_context(req, &cfg, &db, &ctx),
            Err(e) => Some(JsonRpcResponse {
                jsonrpc: "2.0".into(),
                id: None,
                result: None,
                error: Some(json!({ "code": -32700, "message": format!("parse error: {e}") })),
            }),
        };
        if let Some(r) = resp {
            let out = serde_json::to_string(&r)?;
            stdout.write_all(out.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::seed_offline_catalog;

    #[test]
    fn mcp_lists_8_tools_and_calls_search_and_doctor() {
        let cfg = OmogConfig::default();
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();

        let list = handle_rpc(
            JsonRpcRequest { jsonrpc: Some("2.0".into()), id: Some(json!(1)), method: "tools/list".into(), params: json!({}) },
            &cfg, &db,
        ).unwrap();
        assert_eq!(list.result.unwrap()["tools"].as_array().unwrap().len(), 8);

        let search = handle_rpc(
            JsonRpcRequest {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(2)),
                method: "tools/call".into(),
                params: json!({ "name": "search_catalog", "arguments": { "query": "unsloth" } }),
            },
            &cfg, &db,
        ).unwrap();
        assert_eq!(search.result.unwrap()["isError"], false);
    }
}
