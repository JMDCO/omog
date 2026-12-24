use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use crate::quant::estimate_vram_and_kv;
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

/// Bit Face enforces page_size <= 100 (page_size=200 returns HTTP 400).
pub const BITFACE_MODELS_BASE_URL: &str = "https://api.bitface.co/api/v1/models";
pub const BITFACE_PAGE_SIZE: usize = 100;

#[derive(Debug, Clone, Deserialize)]
struct BitFaceEnvelope {
    #[serde(default)]
    data: Option<BitFaceData>,
    #[serde(default)]
    models: Vec<BitFaceModel>,
    #[serde(default)]
    items: Vec<BitFaceModel>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitFaceData {
    #[serde(default)]
    items: Vec<BitFaceModel>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitFaceModel {
    #[serde(default)]
    id: Option<serde_json::Value>,
    #[serde(default)]
    repo_id: Option<String>,
    #[serde(default)]
    publisher: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    huggingface_url: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    has_pickle: Option<bool>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    total_size: Option<u64>,
    #[serde(default)]
    current_version: Option<BitFaceVersion>,
    #[serde(default)]
    torrents: Vec<BitFaceTorrent>,
}

#[derive(Debug, Clone, Deserialize)]
struct BitFaceVersion {
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    has_pickle: Option<bool>,
    #[serde(default)]
    committed_at: Option<String>,
    #[serde(default)]
    bt_link: Option<String>,
    #[serde(default)]
    seeder_count: Option<u32>,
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
    bt_link: Option<String>,
    #[serde(default)]
    magnet: Option<String>,
    #[serde(default)]
    seeder_count: Option<u32>,
    #[serde(default)]
    seeders: Option<u32>,
    #[serde(default)]
    leechers: Option<u32>,
    #[serde(default, rename = "type")]
    torrent_type: Option<String>,
}

fn extract_btih(magnet: &str) -> Option<String> {
    let lower = magnet.to_ascii_lowercase();
    let idx = lower.find("urn:btih:")?;
    let rest = &magnet[idx + 9..];
    let end = rest.find('&').unwrap_or(rest.len());
    let h = rest[..end].trim();
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}

fn extract_btmh(magnet: &str) -> Option<String> {
    let lower = magnet.to_ascii_lowercase();
    let idx = lower.find("urn:btmh:")?;
    let rest = &magnet[idx + 9..];
    let end = rest.find('&').unwrap_or(rest.len());
    let h = rest[..end].trim();
    let h = h.strip_prefix("1220").unwrap_or(h);
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}

pub fn parse_bitface_models_json(body: &str) -> Result<Vec<CatalogBundle>> {
    let resp: BitFaceEnvelope =
        serde_json::from_str(body).map_err(|e| OmogError::Http(format!("bitface parse: {e}")))?;
    let list = if let Some(d) = resp.data {
        d.items
    } else if !resp.models.is_empty() {
        resp.models
    } else {
        resp.items
    };

    let mut out = Vec::with_capacity(list.len());
    for m in list {
        let fallback_id = m.id.as_ref().map(|v| v.to_string());
        let repo_id = m
            .repo_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| m.name.clone().filter(|s| !s.trim().is_empty()))
            .or(fallback_id)
            .unwrap_or_else(|| "bitface/unknown".into());
        let (org, name) = repo_id
            .split_once('/')
            .map(|(o, n)| (o.to_string(), n.to_string()))
            .unwrap_or_else(|| {
                (
                    m.publisher.clone().unwrap_or_else(|| "bitface".into()),
                    m.name.clone().unwrap_or_else(|| repo_id.clone()),
                )
            });

        let cv = m.current_version.as_ref();
        let has_pickle = cv.and_then(|v| v.has_pickle).or(m.has_pickle).unwrap_or(false);
        let size = cv.and_then(|v| v.size_bytes).or(m.total_size).unwrap_or(0);
        let revision = cv
            .and_then(|v| v.revision.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "main".into());
        let release_ts = cv
            .and_then(|v| v.committed_at.clone())
            .or_else(|| m.release_date.clone().map(|d| if d.contains('T') { d } else { format!("{d}T00:00:00Z") }))
            .unwrap_or_else(|| Utc::now().to_rfc3339());
        let quant = crate::quant::parse_quant_label(&name).map(|q| q.label);
        let (est_vram, est_kv) = estimate_vram_and_kv(size, quant.as_deref());

        let mut item_badges = Vec::new();
        if has_pickle {
            item_badges.push("pickle-warning".to_string());
        } else {
            item_badges.push("safetensors-only".to_string());
        }

        // Gather torrents from current_version.torrents (verified v1 API) or top-level torrents.
        let mut all_torrents: Vec<BitFaceTorrent> = cv
            .map(|v| v.torrents.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| m.torrents.clone());

        if all_torrents.is_empty()
            && let Some(bt) = cv.and_then(|v| v.bt_link.clone()).filter(|s| !s.trim().is_empty())
        {
            all_torrents.push(BitFaceTorrent {
                infohash_v1: extract_btih(&bt),
                infohash_v2: extract_btmh(&bt),
                bt_link: Some(bt),
                magnet: None,
                seeder_count: cv.and_then(|v| v.seeder_count),
                seeders: None,
                leechers: None,
                torrent_type: Some("v1".into()),
            });
        }

        // Prefer v1 torrent for librqbit compatibility; keep v2-only only if no v1 exists.
        let chosen = all_torrents
            .iter()
            .find(|t| {
                let link = t.bt_link.as_deref().or(t.magnet.as_deref()).unwrap_or("");
                t.torrent_type.as_deref() == Some("v1")
                    || link.to_ascii_lowercase().contains("urn:btih:")
                    || t.infohash_v1.is_some()
            })
            .cloned()
            .or_else(|| all_torrents.into_iter().next());

        let Some(t) = chosen else {
            continue;
        };

        let magnet = t
            .bt_link
            .clone()
            .or_else(|| t.magnet.clone())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| t.infohash_v1.as_deref().map(|h| format!("magnet:?xt=urn:btih:{h}")))
            .unwrap_or_default();
        if magnet.is_empty() {
            continue;
        }

        let infohash_v1 = t.infohash_v1.clone().or_else(|| extract_btih(&magnet));
        let infohash_v2 = t.infohash_v2.clone().or_else(|| extract_btmh(&magnet));
        let is_v2_only = infohash_v1.is_none()
            && (infohash_v2.is_some()
                || t.torrent_type.as_deref() == Some("v2")
                || magnet.to_ascii_lowercase().contains("urn:btmh:"));
        let seeds = t
            .seeder_count
            .or(t.seeders)
            .or_else(|| cv.and_then(|v| v.seeder_count))
            .unwrap_or(0);
        let leeches = t.leechers.unwrap_or(0);

        let mut vbadges = item_badges.clone();
        if is_v2_only {
            vbadges.push("v2-only-unsupported".into());
        }
        if seeds > 0 {
            vbadges.push("swarm-seeded".into());
        }
        if seeds > 0 && seeds < 5 {
            vbadges.push("endangered".into());
        }

        let item_id = format!("model:{repo_id}");
        let variant_id = format!(
            "bf-{}",
            infohash_v1
                .as_deref()
                .or(infohash_v2.as_deref())
                .unwrap_or(&repo_id)
                .chars()
                .take(16)
                .collect::<String>()
        );
        let summary = m
            .summary
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                m.huggingface_url
                    .as_deref()
                    .map(|u| format!("Bit Face indexed model · {u}"))
                    .unwrap_or_else(|| "Bit Face indexed model (v1 magnet preferred)".into())
            });

        let mut tags = vec!["bitface".to_string()];
        for tag in m.tags.into_iter().take(12) {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }

        out.push(CatalogBundle {
            item: CatalogItem {
                id: item_id.clone(),
                item_type: "model".into(),
                slug: repo_id.to_ascii_lowercase().replace('/', "-"),
                org,
                name,
                category: "llm".into(),
                repo_id,
                version: revision.chars().take(12).collect(),
                revision,
                family: "bitface".into(),
                summary,
                license: m.license.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "UNKNOWN".into()),
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json: r#"["safetensors"]"#.into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "indexer_key".into(),
                badges_json: serde_json::to_string(&vbadges).unwrap_or_else(|_| "[]".into()),
                tags_json: serde_json::to_string(&tags).unwrap_or_else(|_| r#"["bitface"]"#.into()),
                source_adapter: "bitface".into(),
                release_ts,
                min_vram_gb: est_vram,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: seeds,
            },
            variants: vec![VariantRecord {
                id: variant_id,
                item_id,
                infohash_v1,
                infohash_v2,
                quant_label: quant,
                files_json: "[]".into(),
                size_bytes: size,
                est_vram_gb: est_vram,
                est_kv_gb_per_8k: est_kv,
                magnet_uri: magnet,
                magnet_v2_only: is_v2_only,
                seeds,
                leechers: leeches,
                has_pickle,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "indexer_key".into(),
                packing_version: None,
                webseeds_json: "[]".into(),
                badges_json: serde_json::to_string(&vbadges).unwrap_or_else(|_| "[]".into()),
                trust_json: "{}".into(),
            }],
        });
    }
    Ok(out)
}

async fn fetch_bitface_page(
    client: &reqwest::Client,
    page: usize,
    page_size: usize,
    query: Option<&str>,
) -> Result<Vec<CatalogBundle>> {
    let mut req = client.get(BITFACE_MODELS_BASE_URL).query(&[
        ("page", page.max(1).to_string()),
        ("page_size", page_size.clamp(1, BITFACE_PAGE_SIZE).to_string()),
    ]);
    if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.query(&[("q", q)]);
    }
    let body = req
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .text()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;
    parse_bitface_models_json(&body)
}

/// Live read-only poll of Bit Face models API (page_size=100, fetches page 2 if full so all ~125 models load).
pub async fn fetch_bitface_models() -> Result<Vec<CatalogBundle>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let mut all = fetch_bitface_page(&client, 1, BITFACE_PAGE_SIZE, None).await?;
    if all.len() >= BITFACE_PAGE_SIZE
        && let Ok(page2) = fetch_bitface_page(&client, 2, BITFACE_PAGE_SIZE, None).await
    {
        all.extend(page2);
    }
    Ok(all)
}

/// Targeted live search against Bit Face /api/v1/models?q=...
pub async fn search_bitface_models(query: &str, limit: usize) -> Result<Vec<CatalogBundle>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    fetch_bitface_page(&client, 1, limit.clamp(1, BITFACE_PAGE_SIZE), Some(q)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bitface_v1_api_envelope_and_prefers_v1_magnet() {
        let fixture = r#"{
            "data": {
                "items": [
                    {
                        "id": 204,
                        "repo_id": "MiniMaxAI/MiniMax-M3.1-Flash",
                        "publisher": "MiniMaxAI",
                        "name": "MiniMax-M3.1-Flash",
                        "huggingface_url": "https://huggingface.co/MiniMaxAI/MiniMax-M3.1-Flash",
                        "release_date": "2026-10-17",
                        "summary": "Multimodal MoE model.",
                        "license": "minimax-community",
                        "tags": ["safetensors", "moe"],
                        "current_version": {
                            "id": 207,
                            "revision": "ce7f4df87d2e05262f5775f373dac4772f134041",
                            "size_bytes": 252446158739,
                            "has_pickle": false,
                            "committed_at": "2026-11-05T00:55:30Z",
                            "bt_link": "magnet:?xt=urn:btih:cc74b6a0cecb285f1d48197e5f760e3c846df39e&tr=https%3A%2F%2Ftr1.bitface.co%2Fannounce",
                            "seeder_count": 7,
                            "torrents": [
                                {
                                    "type": "v2",
                                    "bt_link": "magnet:?xt=urn:btmh:122093ea98403cc76bbd7f3edefc263ed753e3e095f35efa123d91838325e50d280b",
                                    "seeder_count": 3
                                },
                                {
                                    "type": "v1",
                                    "bt_link": "magnet:?xt=urn:btih:cc74b6a0cecb285f1d48197e5f760e3c846df39e&tr=https%3A%2F%2Ftr1.bitface.co%2Fannounce",
                                    "seeder_count": 7
                                }
                            ]
                        }
                    }
                ]
            }
        }"#;

        let bundles = parse_bitface_models_json(fixture).unwrap();
        assert_eq!(bundles.len(), 1);
        let b = &bundles[0];
        assert_eq!(b.item.id, "model:MiniMaxAI/MiniMax-M3.1-Flash");
        assert_eq!(b.item.source_adapter, "bitface");
        assert_eq!(b.item.seeders, 7);
        assert_eq!(b.variants[0].size_bytes, 252446158739);
        assert_eq!(
            b.variants[0].infohash_v1.as_deref(),
            Some("cc74b6a0cecb285f1d48197e5f760e3c846df39e")
        );
        assert!(!b.variants[0].magnet_v2_only);
        assert!(b.variants[0].magnet_uri.contains("urn:btih:cc74b6a0cecb285f1d48197e5f760e3c846df39e"));
    }
}
