use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use crate::quant::estimate_vram_and_kv;
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

pub const BITFACE_MODELS_URL: &str = "https://api.bitface.co/api/v1/models?page=1&page_size=25";

#[derive(Debug, Clone, Deserialize)]
struct BitFaceResponse {
    #[serde(default)]
    models: Vec<BitFaceModel>,
    #[serde(default)]
    items: Vec<BitFaceModel>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitFaceModel {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    repo_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    has_pickle: Option<bool>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    total_size: Option<u64>,
    #[serde(default)]
    torrents: Vec<BitFaceTorrent>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitFaceTorrent {
    #[serde(default)]
    infohash_v1: Option<String>,
    #[serde(default)]
    infohash_v2: Option<String>,
    #[serde(default)]
    magnet: Option<String>,
    #[serde(default)]
    seeders: Option<u32>,
    #[serde(default)]
    leechers: Option<u32>,
    #[serde(default, rename = "type")]
    torrent_type: Option<String>,
}

/// Live read-only poll of Bit Face models API.
/// Selects v1 entries for librqbit 9.1 compatibility and explicitly flags v2-only entries (`magnet_v2_only = true`).
pub async fn fetch_bitface_models() -> Result<Vec<CatalogBundle>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let resp: BitFaceResponse = client
        .get(BITFACE_MODELS_URL)
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .json()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;

    let list = if !resp.models.is_empty() {
        resp.models
    } else {
        resp.items
    };

    let mut out = Vec::new();
    for m in list {
        let repo_id = m
            .repo_id
            .or(m.name)
            .or(m.id)
            .unwrap_or_else(|| "bitface/unknown".into());
        let (org, name) = repo_id
            .split_once('/')
            .map(|(o, n)| (o.to_string(), n.to_string()))
            .unwrap_or_else(|| ("bitface".into(), repo_id.clone()));
        let has_pickle = m.has_pickle.unwrap_or(false);
        let size = m.total_size.unwrap_or(0);
        let quant = crate::quant::parse_quant_label(&name).map(|q| q.label);
        let (est_vram, est_kv) = estimate_vram_and_kv(size, quant.as_deref());

        let mut item_badges = Vec::new();
        if has_pickle {
            item_badges.push("pickle-warning".to_string());
        } else {
            item_badges.push("safetensors-only".to_string());
        }

        let item_id = format!("model:{repo_id}");
        let mut variants = Vec::new();

        for (idx, t) in m.torrents.into_iter().enumerate() {
            let is_v2_only = t.infohash_v1.is_none()
                && (t.infohash_v2.is_some()
                    || t.torrent_type.as_deref() == Some("v2")
                    || t.magnet
                        .as_deref()
                        .map(|u| u.contains("urn:btmh:") && !u.contains("urn:btih:"))
                        .unwrap_or(false));
            let mut vbadges = item_badges.clone();
            if is_v2_only {
                vbadges.push("v2-only-unsupported".into());
            }
            if t.seeders.unwrap_or(0) > 0 {
                vbadges.push("swarm-seeded".into());
            }
            variants.push(VariantRecord {
                id: format!(
                    "bf-{}-{}",
                    repo_id.to_ascii_lowercase().replace('/', "-"),
                    idx
                ),
                item_id: item_id.clone(),
                infohash_v1: t.infohash_v1,
                infohash_v2: t.infohash_v2,
                quant_label: quant.clone(),
                files_json: "[]".into(),
                size_bytes: size,
                est_vram_gb: est_vram,
                est_kv_gb_per_8k: est_kv,
                magnet_uri: t.magnet.unwrap_or_default(),
                magnet_v2_only: is_v2_only,
                seeds: t.seeders.unwrap_or(0),
                leechers: t.leechers.unwrap_or(0),
                has_pickle,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "indexer_key".into(),
                packing_version: Some("v1".into()),
                webseeds_json: "[]".into(),
                badges_json: serde_json::to_string(&vbadges).unwrap_or_else(|_| "[]".into()),
                trust_json: serde_json::json!({ "has_pickle": has_pickle, "v2_only": is_v2_only }).to_string(),
            });
        }

        out.push(CatalogBundle {
            item: CatalogItem {
                id: item_id,
                item_type: "model".into(),
                slug: repo_id.to_ascii_lowercase().replace('/', "-"),
                org,
                name,
                category: "llm".into(),
                repo_id,
                version: "main".into(),
                revision: "main".into(),
                family: "bitface".into(),
                summary: "Indexed via Bit Face API (v1 entry preferred for librqbit 9.1)".into(),
                license: m.license.unwrap_or_else(|| "UNKNOWN".into()),
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json: r#"["safetensors"]"#.into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "indexer_key".into(),
                badges_json: serde_json::to_string(&item_badges).unwrap_or_else(|_| "[]".into()),
                tags_json: r#"["bitface"]"#.into(),
                source_adapter: "bitface".into(),
                release_ts: Utc::now().to_rfc3339(),
                min_vram_gb: est_vram,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            },
            variants,
        });
    }
    Ok(out)
}
