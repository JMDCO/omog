pub mod bitface;
pub mod huggingface;
pub mod modeltorrent;
pub mod nostrface;
pub mod openface;

use crate::db::{CatalogItem, Database, VariantRecord};
use crate::error::Result;
use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct CatalogBundle {
    pub item: CatalogItem,
    pub variants: Vec<VariantRecord>,
}

#[async_trait]
pub trait IndexAdapter: Send + Sync {
    fn name(&self) -> &str;
    async fn search(&self, query: &str) -> Result<Vec<CatalogBundle>>;
    async fn resolve(&self, id: &str) -> Result<Option<CatalogBundle>>;
}

#[async_trait]
pub trait FeedAdapter: Send + Sync {
    fn name(&self) -> &str;
    async fn latest_drops(&self, limit: usize) -> Result<Vec<CatalogBundle>>;
}

/// Built-in curated open-source AI tools feed (offline metadata, zero live downloads).
pub struct CuratedToolsFeed;

impl CuratedToolsFeed {
    pub fn curated_bundles() -> Vec<CatalogBundle> {
        let tools = [
            ("unslothai", "unsloth", "Fine-tuning", "2x faster LLM fine-tuning & dynamic GGUF quantization toolkit", "Apache-2.0", "tool-unsloth-v2026", 185_000_000u64, "1111111111111111111111111111111111111111"),
            ("ggml-org", "llama.cpp", "Inference", "C/C++ LLM inference engine (Vulkan & ROCm backends, GGUF runtime)", "MIT", "tool-llamacpp-v1.2.0", 92_000_000u64, "2222222222222222222222222222222222222222"),
            ("ollama", "ollama", "Inference", "Local model runner and OpenAI-compatible API server", "MIT", "tool-ollama-linux", 410_000_000u64, "3333333333333333333333333333333333333333"),
            ("omlx", "oMLX", "Inference", "Apple Silicon MLX model server and local runtime", "Apache-2.0", "tool-omlx-release", 64_000_000u64, "4444444444444444444444444444444444444444"),
            ("freetoken", "FreeToken", "Agent", "Open-source local AI agent and token router", "Apache-2.0", "tool-freetoken-release", 48_000_000u64, "5555555555555555555555555555555555555555"),
            ("hermes", "Hermes", "Agent", "Autonomous coding and production assistant runtime", "MIT", "tool-hermes-release", 75_000_000u64, "6666666666666666666666666666666666666666"),
            ("opencode", "OpenCode", "Agent", "Terminal-first open-source AI coding agent", "MIT", "tool-opencode-release", 54_000_000u64, "7777777777777777777777777777777777777777"),
        ];

        tools
            .into_iter()
            .map(|(org, name, family, summary, license, var_id, size_bytes, ih1)| {
                let id = format!("{org}/{}", name.to_ascii_lowercase());
                CatalogBundle {
                    item: CatalogItem {
                        id: id.clone(),
                        asset_type: "tool".into(),
                        org: org.into(),
                        name: name.into(),
                        family: family.into(),
                        summary: summary.into(),
                        license: license.into(),
                        tags_json: serde_json::json!(["tool", family.to_ascii_lowercase(), "curated"]).to_string(),
                        source_adapter: "curated-tools".into(),
                        release_ts: "2026-12-19T00:00:00Z".into(),
                        min_vram_gb: 0.0,
                    },
                    variants: vec![VariantRecord {
                        id: var_id.into(),
                        item_id: id,
                        infohash_v1: Some(ih1.into()),
                        infohash_v2: None,
                        quant_label: Some("source-tarball".into()),
                        files_json: serde_json::json!([format!("{name}-linux-x86_64.tar.gz")]).to_string(),
                        size_bytes,
                        est_vram_gb: 0.0,
                        est_kv_gb_per_8k: 0.0,
                        magnet_uri: format!("magnet:?xt=urn:btih:{ih1}&dn={name}"),
                        seeds: 12,
                        leechers: 1,
                        has_pickle: false,
                        terms_gated: false,
                        trust_json: serde_json::json!({"sig_scheme":"minisign","verified_org":true}).to_string(),
                    }],
                }
            })
            .collect()
    }
}

#[async_trait]
impl FeedAdapter for CuratedToolsFeed {
    fn name(&self) -> &str {
        "curated-tools"
    }

    async fn latest_drops(&self, limit: usize) -> Result<Vec<CatalogBundle>> {
        Ok(Self::curated_bundles().into_iter().take(limit).collect())
    }
}

/// Seed the local SQLite database with offline curated tools & sample open-weight catalog entries
/// if empty, so TUI / Web UI / CLI / MCP have rich data immediately without live network calls.
pub fn seed_offline_catalog(db: &Database) -> Result<usize> {
    if !db.list_catalog(None, None)?.is_empty() {
        return Ok(0);
    }
    let mut count = 0usize;
    for bundle in CuratedToolsFeed::curated_bundles() {
        db.upsert_catalog_item(&bundle.item)?;
        for v in &bundle.variants {
            db.upsert_variant(v)?;
        }
        count += 1;
    }
    // Also seed sample open-weight entries demonstrating Quant Matrix, VRAM fit, and terms-gated flags.
    let sample_weights = vec![
        CatalogBundle {
            item: CatalogItem {
                id: "unsloth/qwen3-32b-gguf".into(),
                asset_type: "weight".into(),
                org: "unsloth".into(),
                name: "Qwen3-32B-GGUF".into(),
                family: "Qwen3".into(),
                summary: "Dynamic GGUF quants of Qwen3 32B (Model Packing Standard v1.1 hybrid swarm)".into(),
                license: "Apache-2.0".into(),
                tags_json: r#"["gguf","llm","mps-v1.1"]"#.into(),
                source_adapter: "nostrface".into(),
                release_ts: "2026-12-19T18:00:00Z".into(),
                min_vram_gb: 21.5,
            },
            variants: vec![
                VariantRecord {
                    id: "qwen3-32b-q4km".into(),
                    item_id: "unsloth/qwen3-32b-gguf".into(),
                    infohash_v1: Some("a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1".into()),
                    infohash_v2: Some("b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1".into()),
                    quant_label: Some("Q4_K_M".into()),
                    files_json: r#"["Qwen3-32B-Q4_K_M.gguf"]"#.into(),
                    size_bytes: 19_800_000_000,
                    est_vram_gb: 22.2,
                    est_kv_gb_per_8k: 1.1,
                    magnet_uri: "magnet:?xt=urn:btih:a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1&dn=Qwen3-32B-Q4_K_M".into(),
                    seeds: 28,
                    leechers: 6,
                    has_pickle: false,
                    terms_gated: false,
                    trust_json: r#"{"nostr_sig":true,"sha256_manifest":true}"#.into(),
                },
                VariantRecord {
                    id: "qwen3-32b-q80".into(),
                    item_id: "unsloth/qwen3-32b-gguf".into(),
                    infohash_v1: Some("a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2".into()),
                    infohash_v2: None,
                    quant_label: Some("Q8_0".into()),
                    files_json: r#"["Qwen3-32B-Q8_0.gguf"]"#.into(),
                    size_bytes: 34_800_000_000,
                    est_vram_gb: 39.0,
                    est_kv_gb_per_8k: 1.9,
                    magnet_uri: "magnet:?xt=urn:btih:a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2&dn=Qwen3-32B-Q8_0".into(),
                    seeds: 4,
                    leechers: 2,
                    has_pickle: false,
                    terms_gated: false,
                    trust_json: r#"{"nostr_sig":true,"sha256_manifest":true}"#.into(),
                },
            ],
        },
        CatalogBundle {
            item: CatalogItem {
                id: "meta-llama/llama-4-scout-17b-16e".into(),
                asset_type: "weight".into(),
                org: "meta-llama".into(),
                name: "Llama-4-Scout-17B-16E".into(),
                family: "Llama-4".into(),
                summary: "Terms-gated MoE weights (never auto-approved; requires explicit human review)".into(),
                license: "Llama-4-Community".into(),
                tags_json: r#"["moe","terms-gated"]"#.into(),
                source_adapter: "openface".into(),
                release_ts: "2026-12-18T12:00:00Z".into(),
                min_vram_gb: 68.0,
            },
            variants: vec![VariantRecord {
                id: "llama4-scout-q4km".into(),
                item_id: "meta-llama/llama-4-scout-17b-16e".into(),
                infohash_v1: Some("a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3".into()),
                infohash_v2: None,
                quant_label: Some("Q4_K_M".into()),
                files_json: r#"["Llama-4-Scout-Q4_K_M.gguf"]"#.into(),
                size_bytes: 64_000_000_000,
                est_vram_gb: 71.7,
                est_kv_gb_per_8k: 3.6,
                magnet_uri: "magnet:?xt=urn:btih:a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3&dn=Llama-4-Scout-Q4_K_M".into(),
                seeds: 19,
                leechers: 5,
                has_pickle: false,
                terms_gated: true,
                trust_json: r#"{"verified_org":true,"terms_gated":true}"#.into(),
            }],
        },
    ];
    for bundle in sample_weights {
        db.upsert_catalog_item(&bundle.item)?;
        for v in &bundle.variants {
            db.upsert_variant(v)?;
        }
        count += 1;
    }
    Ok(count)
}
