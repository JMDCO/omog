use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

pub const OPENFACE_STATS_URL: &str = "https://openface.co/api/v1/stats";

#[derive(Debug, Clone, Deserialize)]
pub struct OpenFaceJsonlRecord {
    pub repo_id: String,
    #[serde(default)]
    pub item_type: Option<String>,
    #[serde(default)]
    pub infohash_v1: Option<String>,
    #[serde(default)]
    pub infohash_v2: Option<String>,
    #[serde(default)]
    pub magnet: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub seeders: Option<u32>,
    #[serde(default)]
    pub leechers: Option<u32>,
    #[serde(default)]
    pub verified_org: Option<bool>,
    #[serde(default)]
    pub has_pickle: Option<bool>,
}

pub fn parse_openface_jsonl_line(line: &str) -> Option<CatalogBundle> {
    let rec: OpenFaceJsonlRecord = serde_json::from_str(line).ok()?;
    let (org, name) = rec
        .repo_id
        .split_once('/')
        .map(|(o, n)| (o.to_string(), n.to_string()))
        .unwrap_or_else(|| ("openface".into(), rec.repo_id.clone()));
    let item_type = rec.item_type.unwrap_or_else(|| "model".into());
    let has_pickle = rec.has_pickle.unwrap_or(false);
    let verified = rec.verified_org.unwrap_or(false);
    let seeds = rec.seeders.unwrap_or(0);
    let mut badges = vec!["mps-v1.1".to_string()];
    if verified {
        badges.push("upstream-signed".into());
    }
    if has_pickle {
        badges.push("pickle-warning".into());
    } else {
        badges.push("safetensors-only".into());
    }
    if seeds > 0 {
        badges.push("swarm-seeded".into());
    }

    let item_id = format!("{item_type}:{}", rec.repo_id);
    let magnet = rec.magnet.unwrap_or_else(|| {
        rec.infohash_v1
            .as_deref()
            .map(|h| format!("magnet:?xt=urn:btih:{h}"))
            .unwrap_or_default()
    });
    let variant_id = format!(
        "of-{}",
        rec.infohash_v1
            .as_deref()
            .unwrap_or(&rec.repo_id)
            .chars()
            .take(16)
            .collect::<String>()
    );
    let trust_source = if verified { "verified_org" } else { "indexer_key" }.to_string();

    Some(CatalogBundle {
        item: CatalogItem {
            id: item_id.clone(),
            item_type,
            slug: rec.repo_id.to_ascii_lowercase().replace('/', "-"),
            org,
            name,
            category: "llm".into(),
            repo_id: rec.repo_id,
            version: "main".into(),
            revision: "main".into(),
            family: "openface".into(),
            summary: "OpenFace catalog record (Model Packing Standard v1.1)".into(),
            license: rec.license.unwrap_or_else(|| "UNKNOWN".into()),
            platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
            formats_json: r#"["safetensors"]"#.into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: trust_source.clone(),
            badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
            tags_json: r#"["openface","mps-v1.1"]"#.into(),
            source_adapter: "openface".into(),
            release_ts: Utc::now().to_rfc3339(),
            min_vram_gb: 0.0,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        },
        variants: vec![VariantRecord {
            id: variant_id,
            item_id,
            infohash_v1: rec.infohash_v1,
            infohash_v2: rec.infohash_v2,
            quant_label: None,
            files_json: "[]".into(),
            size_bytes: rec.size_bytes.unwrap_or(0),
            est_vram_gb: 0.0,
            est_kv_gb_per_8k: 0.0,
            magnet_uri: magnet,
            magnet_v2_only: false,
            seeds,
            leechers: rec.leechers.unwrap_or(0),
            has_pickle,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source,
            packing_version: Some("mps-1.1".into()),
            webseeds_json: "[]".into(),
            badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
            trust_json: serde_json::json!({ "verified_org": verified, "has_pickle": has_pickle }).to_string(),
        }],
    })
}

/// Live read-only stats ping against OpenFace (does not download the 78MB full catalog during quick sync).
pub async fn fetch_openface_stats() -> Result<serde_json::Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let val = client
        .get(OPENFACE_STATS_URL)
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .json::<serde_json::Value>()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;
    Ok(val)
}
