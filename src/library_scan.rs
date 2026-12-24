use crate::config::OmogConfig;
use crate::db::{Database, LibraryEntry};
use crate::error::Result;
use crate::promote::read_sidecar_meta;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const WEIGHT_EXTS: &[&str] = &[
    "gguf",
    "safetensors",
    "bin",
    "onnx",
    "pt",
    "pth",
    "ckpt",
    "ggml",
    "exl2",
];

const DATASET_EXTS: &[&str] = &[
    "parquet",
    "jsonl",
    "arrow",
    "csv",
    "tsv",
    "tar",
    "gz",
    "zip",
    "zst",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryScanReport {
    pub discovered: usize,
    pub existing: usize,
    pub total: usize,
    pub scanned: usize,
    pub present: usize,
    pub missing: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
struct DiscoveredItem {
    dest_path: PathBuf,
    item_type: String,
    category: String,
    size_bytes: u64,
    ready_for: Vec<String>,
    vetting_status: String,
    rel_slug: String,
}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
        .unwrap_or(false)
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.starts_with('.'))
        .unwrap_or(false)
}

fn dir_total_size(path: &Path, depth: usize) -> u64 {
    if depth > 6 {
        return 0;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut sum = 0u64;
    let Ok(rd) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in rd.flatten() {
        sum = sum.saturating_add(dir_total_size(&entry.path(), depth + 1));
    }
    sum
}

fn infer_ready_for(path: &Path, item_type: &str) -> Vec<String> {
    if item_type == "tool" {
        return vec!["cli".into()];
    }
    if item_type == "dataset" {
        return vec!["datasets".into()];
    }
    let mut out = Vec::new();
    let mut check_ext = |p: &Path| {
        if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            match ext.to_ascii_lowercase().as_str() {
                "gguf" | "ggml" => {
                    if !out.iter().any(|x| x == "llama.cpp") {
                        out.push("llama.cpp".into());
                    }
                }
                "safetensors" | "bin" | "pt" | "pth" | "ckpt" => {
                    if !out.iter().any(|x| x == "transformers") {
                        out.push("transformers".into());
                    }
                }
                "onnx" if !out.iter().any(|x| x == "onnxruntime") => {
                    out.push("onnxruntime".into());
                }
                _ => {}
            }
        }
    };
    if path.is_file() {
        check_ext(path);
    } else if let Ok(rd) = std::fs::read_dir(path) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                check_ext(&p);
            }
        }
    }
    out
}

fn slugify_rel(rel: &Path) -> String {
    rel.to_string_lossy()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string()
}

fn sidecar_vetting_status(dir: &Path) -> String {
    if let Ok(Some(meta)) = read_sidecar_meta(dir) {
        let s = meta.verification.vetting_status.trim().to_ascii_lowercase();
        if matches!(s.as_str(), "vetted" | "unvetted" | "quarantined") {
            return s;
        }
    }
    "unvetted".into()
}

/// Decides whether dir itself is a single logical model/dataset bundle (e.g. a HuggingFace
/// repo folder like tts/ResembleAI__chatterbox containing config.json or weight files),
/// versus a grouping/category container directory (like llm/ or Models/).
fn is_bundle_dir(dir: &Path, is_root: bool, item_type: &str) -> bool {
    if is_root {
        return false;
    }
    if dir.join("omog-meta.json").is_file()
        || dir.join(".torrent-meta.json").is_file()
        || dir.join("config.json").is_file()
        || dir.join("model.safetensors.index.json").is_file()
        || dir.join("tokenizer.json").is_file()
        || dir.join("dataset_info.json").is_file()
    {
        return true;
    }
    let exts = if item_type == "dataset" {
        DATASET_EXTS
    } else {
        WEIGHT_EXTS
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut matching_files = 0usize;
    let mut subdirs = 0usize;
    for entry in rd.flatten() {
        let p = entry.path();
        if is_hidden(&p) {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if m.file_type().is_symlink() {
            continue;
        }
        if m.is_dir() {
            subdirs += 1;
        } else if m.is_file() && has_ext(&p, exts) {
            matching_files += 1;
        }
    }
    if matching_files > 0 && subdirs == 0 {
        let dir_name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_category_name = matches!(
            dir_name.as_str(),
            "llm" | "llms" | "tts" | "stt" | "asr" | "image" | "images" | "video"
                | "audio" | "vision" | "embeddings" | "embedding" | "lora" | "loras"
                | "checkpoints" | "vae" | "gguf" | "models" | "datasets" | "misc"
        );
        if !is_category_name {
            return true;
        }
    }
    false
}

fn scan_models_or_datasets_dir(
    root: &Path,
    dir: &Path,
    default_item_type: &str,
    depth: usize,
    out: &mut Vec<DiscoveredItem>,
) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();

    for path in entries {
        if is_hidden(&path) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let first_comp = rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let item_type = if default_item_type == "dataset" || first_comp == "datasets" {
            "dataset"
        } else {
            default_item_type
        };
        let category = if rel.components().count() > 1 {
            first_comp.clone()
        } else if item_type == "dataset" {
            "dataset".into()
        } else {
            "general".into()
        };

        if meta.is_dir() {
            if is_bundle_dir(&path, false, item_type) {
                let size_bytes = dir_total_size(&path, 0);
                out.push(DiscoveredItem {
                    ready_for: infer_ready_for(&path, item_type),
                    vetting_status: sidecar_vetting_status(&path),
                    rel_slug: slugify_rel(rel),
                    dest_path: path,
                    item_type: item_type.into(),
                    category,
                    size_bytes,
                });
            } else {
                scan_models_or_datasets_dir(root, &path, item_type, depth + 1, out);
            }
        } else if meta.is_file() {
            let exts = if item_type == "dataset" {
                DATASET_EXTS
            } else {
                WEIGHT_EXTS
            };
            if has_ext(&path, exts) {
                out.push(DiscoveredItem {
                    ready_for: infer_ready_for(&path, item_type),
                    vetting_status: "unvetted".into(),
                    rel_slug: slugify_rel(rel),
                    dest_path: path,
                    item_type: item_type.into(),
                    category,
                    size_bytes: meta.len(),
                });
            }
        }
    }
}

fn scan_tools_dir(root: &Path, out: &mut Vec<DiscoveredItem>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();

    for path in entries {
        if is_hidden(&path) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if !meta.is_dir() && !meta.is_file() {
            continue;
        }
        let rel_slug = slugify_rel(path.strip_prefix(root).unwrap_or(&path));
        let size_bytes = if meta.is_dir() {
            dir_total_size(&path, 0)
        } else {
            meta.len()
        };
        let vetting_status = if meta.is_dir() {
            sidecar_vetting_status(&path)
        } else {
            "unvetted".into()
        };
        out.push(DiscoveredItem {
            dest_path: path,
            item_type: "tool".into(),
            category: "ai-tools".into(),
            size_bytes,
            ready_for: vec!["cli".into()],
            vetting_status,
            rel_slug,
        });
    }
}

/// Strictly non-destructive, idempotent scan of configured library directories.
/// Discovers existing models, tools, and datasets and indexes them into library_entries
/// without moving, renaming, modifying, deleting, or auto-seeding any file.
pub fn scan_library_dirs(cfg: &OmogConfig, db: &Database) -> Result<LibraryScanReport> {
    let existing_entries = db.list_library(None)?;
    let mut by_path: HashMap<String, LibraryEntry> = HashMap::new();
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut present = 0usize;
    let mut missing = 0usize;
    let mut total_bytes = 0u64;

    for e in existing_entries {
        used_ids.insert(e.id.clone());
        let p = Path::new(&e.dest_path);
        if p.exists() {
            present += 1;
            let sz = if p.is_dir() {
                dir_total_size(p, 0)
            } else {
                std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
            };
            total_bytes = total_bytes.saturating_add(sz);
            if sz > 0 && e.size_bytes != sz {
                let _ = db.update_library_size(&e.id, sz);
            }
        } else {
            missing += 1;
        }
        by_path.insert(e.dest_path.clone(), e);
    }

    let mut discovered_items: Vec<DiscoveredItem> = Vec::new();
    let mut scanned_roots: HashSet<PathBuf> = HashSet::new();

    if cfg.weights_library_dir.is_dir() {
        scanned_roots.insert(cfg.weights_library_dir.clone());
        scan_models_or_datasets_dir(
            &cfg.weights_library_dir,
            &cfg.weights_library_dir,
            "model",
            0,
            &mut discovered_items,
        );
    }

    let tools_dir = cfg.effective_tools_dir();
    if tools_dir.is_dir() && !scanned_roots.contains(&tools_dir) {
        scanned_roots.insert(tools_dir.clone());
        scan_tools_dir(&tools_dir, &mut discovered_items);
    }

    if cfg.separate_datasets_dir {
        // Configured separate Datasets folder.
        let ds_dir = cfg.datasets_library_dir.clone();
        if ds_dir.is_dir() && !scanned_roots.contains(&ds_dir) {
            scanned_roots.insert(ds_dir.clone());
            scan_models_or_datasets_dir(&ds_dir, &ds_dir, "dataset", 0, &mut discovered_items);
        }
    } else if let Some(parent) = cfg.weights_library_dir.parent() {
        // Legacy behaviour: also pick up a Datasets folder beside the Models library.
        for cand in ["Datasets", "datasets"] {
            let ds_dir = parent.join(cand);
            if ds_dir.is_dir() && !scanned_roots.contains(&ds_dir) {
                scanned_roots.insert(ds_dir.clone());
                scan_models_or_datasets_dir(&ds_dir, &ds_dir, "dataset", 0, &mut discovered_items);
            }
        }
    }

    let mut discovered = 0usize;
    let mut existing = 0usize;
    let now = Utc::now().to_rfc3339();

    for item in discovered_items {
        let dest_str = item.dest_path.to_string_lossy().to_string();
        if let Some(prev) = by_path.get(&dest_str) {
            existing += 1;
            if item.size_bytes > 0 && prev.size_bytes != item.size_bytes {
                let _ = db.update_library_size(&prev.id, item.size_bytes);
            }
            continue;
        }
        let base_id = format!("local:{}:{}", item.item_type, item.rel_slug);
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while used_ids.contains(&id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }
        used_ids.insert(id.clone());

        let ready_json = serde_json::to_string(&item.ready_for).unwrap_or_else(|_| "[]".into());
        let entry = LibraryEntry {
            id,
            item_type: item.item_type,
            category: item.category,
            dest_path: dest_str.clone(),
            verified_sha256: String::new(),
            header_check: "discovered".into(),
            vetting_status: item.vetting_status,
            ready_for_json: ready_json,
            seeding_active: false,
            added_ts: now.clone(),
            size_bytes: item.size_bytes,
            torrent_path: None,
            magnet_uri: None,
            quarantine_report: None,
        };
        db.upsert_library_entry(&entry)?;
        by_path.insert(dest_str, entry);
        discovered += 1;
        present += 1;
        total_bytes = total_bytes.saturating_add(item.size_bytes);
    }

    let total = by_path.len();
    Ok(LibraryScanReport {
        discovered,
        existing,
        total,
        scanned: total,
        present,
        missing,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scan_discovers_nested_models_tools_datasets_idempotently_and_non_destructively() {
        let tmp = tempdir().unwrap();
        let models_dir = tmp.path().join("Models");
        let tools_dir = tmp.path().join("AI-Tools");
        let datasets_dir = tmp.path().join("Datasets");
        std::fs::create_dir_all(models_dir.join("llm")).unwrap();
        std::fs::create_dir_all(models_dir.join("tts/ResembleAI__chatterbox")).unwrap();
        std::fs::create_dir_all(tools_dir.join("llama-cpp")).unwrap();
        std::fs::create_dir_all(&datasets_dir).unwrap();

        let gguf = models_dir.join("llm/tiny-q4.gguf");
        std::fs::write(&gguf, b"GGUF\x03\x00\x00\x00test-payload").unwrap();
        let cb_cfg = models_dir.join("tts/ResembleAI__chatterbox/config.json");
        let cb_wt = models_dir.join("tts/ResembleAI__chatterbox/model.safetensors");
        std::fs::write(&cb_cfg, b"{\"model\":\"chatterbox\"}").unwrap();
        std::fs::write(&cb_wt, b"safetensors-bytes").unwrap();
        let tool_bin = tools_dir.join("llama-cpp/llama-cli");
        std::fs::write(&tool_bin, b"#!/bin/sh\necho ok\n").unwrap();
        let ds_file = datasets_dir.join("eval.jsonl");
        std::fs::write(&ds_file, b"{\"prompt\":\"hi\"}\n").unwrap();

        let cfg = OmogConfig {
            weights_library_dir: models_dir.clone(),
            tools_library_dir: tools_dir.clone(),
            separate_tools_dir: true,
            ..Default::default()
        };
        let db = Database::open_in_memory().unwrap();

        let r1 = scan_library_dirs(&cfg, &db).unwrap();
        assert_eq!(r1.discovered, 4);
        assert_eq!(r1.existing, 0);
        assert_eq!(r1.total, 4);

        let entries = db.list_library(None).unwrap();
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().all(|e| !e.seeding_active), "scan must never auto-seed");
        assert!(entries.iter().any(|e| e.item_type == "model" && e.dest_path.ends_with("tiny-q4.gguf")));
        assert!(entries.iter().any(|e| e.item_type == "model" && e.dest_path.ends_with("ResembleAI__chatterbox")));
        assert!(entries.iter().any(|e| e.item_type == "tool" && e.dest_path.ends_with("llama-cpp")));
        assert!(entries.iter().any(|e| e.item_type == "dataset" && e.dest_path.ends_with("eval.jsonl")));

        assert_eq!(std::fs::read(&gguf).unwrap(), b"GGUF\x03\x00\x00\x00test-payload");
        assert_eq!(std::fs::read(&cb_wt).unwrap(), b"safetensors-bytes");
        assert_eq!(std::fs::read(&tool_bin).unwrap(), b"#!/bin/sh\necho ok\n");
        assert_eq!(std::fs::read(&ds_file).unwrap(), b"{\"prompt\":\"hi\"}\n");

        let r2 = scan_library_dirs(&cfg, &db).unwrap();
        assert_eq!(r2.discovered, 0);
        assert_eq!(r2.existing, 4);
        assert_eq!(r2.total, 4);
        assert_eq!(db.list_library(None).unwrap().len(), 4);
    }
}

#[cfg(test)]
mod datasets_dir_scan_tests {
    use super::*;

    #[test]
    fn scan_uses_configured_datasets_dir_when_separate_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let models = tmp.path().join("Models");
        let sibling = tmp.path().join("Datasets");
        let custom = tmp.path().join("CustomData");
        for d in [&models, &sibling, &custom] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(sibling.join("legacy.jsonl"), b"{}\n").unwrap();
        std::fs::write(custom.join("custom.jsonl"), b"{}\n").unwrap();

        let mut cfg = OmogConfig {
            weights_library_dir: models.clone(),
            tools_library_dir: tmp.path().join("tools"),
            separate_tools_dir: true,
            separate_datasets_dir: true,
            datasets_library_dir: custom.clone(),
            ..Default::default()
        };
        let db = Database::open_in_memory().unwrap();
        scan_library_dirs(&cfg, &db).unwrap();
        let entries = db.list_library(None).unwrap();
        assert!(entries.iter().any(|e| e.item_type == "dataset" && e.dest_path.ends_with("custom.jsonl")));
        assert!(!entries.iter().any(|e| e.dest_path.ends_with("legacy.jsonl")));

        // Disabled: legacy sibling Datasets folder is scanned again (fallback behaviour).
        cfg.separate_datasets_dir = false;
        scan_library_dirs(&cfg, &db).unwrap();
        let entries = db.list_library(None).unwrap();
        assert!(entries.iter().any(|e| e.item_type == "dataset" && e.dest_path.ends_with("legacy.jsonl")));
    }
}
