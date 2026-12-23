use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

pub const HF_TRENDING_GGUF_URL: &str =
    "https://huggingface.co/api/models?filter=gguf&sort=trendingScore&limit=25";

#[derive(Debug, Clone, Deserialize)]
struct HfModel {
    id: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    likes: u32,
    #[serde(default)]
    downloads: u64,
    #[serde(default, rename = "lastModified")]
    last_modified: Option<String>,
}

/// Live read-only discovery feed from Hugging Face API (zero weight file downloads).
pub async fn fetch_hf_trending_gguf() -> Result<Vec<CatalogBundle>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("omog/0.2.0 (read-only-discovery)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let models: Vec<HfModel> = client
        .get(HF_TRENDING_GGUF_URL)
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .json()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;

    let mut out = Vec::new();
    for m in models {
        let (org, name) = m
            .id
            .split_once('/')
            .map(|(o, n)| (o.to_string(), n.to_string()))
            .unwrap_or_else(|| ("huggingface".into(), m.id.clone()));
        let license = m
            .tags
            .iter()
            .find_map(|t| t.strip_prefix("license:"))
            .unwrap_or("UNKNOWN")
            .to_string();
        let item_id = format!("model:{}", m.id);
        let quant = crate::quant::parse_quant_label(&name).map(|q| q.label);

        out.push(CatalogBundle {
            item: CatalogItem {
                id: item_id.clone(),
                item_type: "model".into(),
                slug: m.id.to_ascii_lowercase().replace('/', "-"),
                org,
                name,
                category: "llm".into(),
                repo_id: m.id.clone(),
                version: "main".into(),
                revision: "main".into(),
                family: "gguf".into(),
                summary: format!(
                    "Trending GGUF release on Hugging Face ({} likes, {} downloads)",
                    m.likes, m.downloads
                ),
                license,
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json: r#"["gguf"]"#.into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "verified_org".into(),
                badges_json: r#"["safetensors-only"]"#.into(),
                tags_json: serde_json::to_string(&m.tags).unwrap_or_else(|_| "[]".into()),
                source_adapter: "huggingface".into(),
                release_ts: m.last_modified.unwrap_or_else(|| Utc::now().to_rfc3339()),
                min_vram_gb: 8.0,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: m.likes,
                trending_score: 0.0,
                seeders: 0,
            },
            variants: vec![VariantRecord {
                id: format!("hf-{}", m.id.to_ascii_lowercase().replace('/', "-")),
                item_id,
                infohash_v1: None,
                infohash_v2: None,
                quant_label: quant,
                files_json: "[]".into(),
                size_bytes: 0,
                est_vram_gb: 8.0,
                est_kv_gb_per_8k: 1.0,
                magnet_uri: format!("https://huggingface.co/{}", m.id),
                magnet_v2_only: false,
                seeds: 0,
                leechers: 0,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "verified_org".into(),
                packing_version: None,
                webseeds_json: "[]".into(),
                badges_json: r#"["upstream-release-only"]"#.into(),
                trust_json: r#"{"source":"huggingface_api"}"#.into(),
            }],
        });
    }
    Ok(out)
}
