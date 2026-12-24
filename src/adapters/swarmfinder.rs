use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use crate::quant::estimate_vram_and_kv;
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

pub const SWARMFINDER_CATALOG_URL: &str = "https://swarm.qcai.uk/api/catalog";

#[derive(Debug, Clone, Deserialize)]
struct SwarmFinderResponse {
    #[serde(default)]
    items: Vec<SwarmFinderItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwarmFinderItem {
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    magnet: Option<String>,
    #[serde(default)]
    reported_seeds: Option<u32>,
    #[serde(default)]
    seeders: Option<u32>,
    #[serde(default)]
    reported_leechers: Option<u32>,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    sites: Vec<SwarmFinderSite>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwarmFinderSite {
    #[serde(default)]
    site: Option<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    torrent_url: Option<String>,
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

pub fn parse_swarmfinder_catalog_json(body: &str) -> Result<Vec<CatalogBundle>> {
    let resp: SwarmFinderResponse =
        serde_json::from_str(body).map_err(|e| OmogError::Http(format!("swarmfinder parse: {e}")))?;
    let mut out = Vec::with_capacity(resp.items.len());
    for it in resp.items {
        let repo_id = it
            .repo
            .filter(|s| !s.trim().is_empty())
            .or_else(|| it.sites.iter().find_map(|s| s.repo.clone()).filter(|s| !s.trim().is_empty()))
            .unwrap_or_default();
        if repo_id.is_empty() {
            continue;
        }
        let infohash_v1 = it.hash.map(|h| h.trim().to_ascii_lowercase()).filter(|h| !h.is_empty());
        let magnet = it
            .magnet
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .or_else(|| infohash_v1.as_deref().map(|h| format!("magnet:?xt=urn:btih:{h}")))
            .unwrap_or_default();
        if magnet.is_empty() {
            continue;
        }

        let is_dataset = it.sites.iter().any(|s| {
            s.url
                .as_deref()
                .map(|u| u.contains("/datasets/"))
                .unwrap_or(false)
        });
        let item_type = if is_dataset { "dataset" } else { "model" }.to_string();
        let (org, name) = repo_id
            .split_once('/')
            .map(|(o, n)| (o.to_string(), n.to_string()))
            .unwrap_or_else(|| ("swarmfinder".into(), repo_id.clone()));

        let seeds = it.reported_seeds.or(it.seeders).unwrap_or(0);
        let leeches = it.reported_leechers.unwrap_or(0);
        let size = it
            .size_bytes
            .or_else(|| it.sites.iter().find_map(|s| s.size_bytes))
            .unwrap_or(0);
        let license = it
            .sites
            .iter()
            .find_map(|s| s.license.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "UNKNOWN".into());
        let revision = it
            .sites
            .iter()
            .find_map(|s| s.revision.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "main".into());
        let site_names: Vec<String> = it
            .sites
            .iter()
            .filter_map(|s| s.site.clone())
            .collect();
        let torrent_urls: Vec<String> = it
            .sites
            .iter()
            .filter_map(|s| s.torrent_url.clone())
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .collect();

        let quant = if item_type == "model" {
            crate::quant::parse_quant_label(&name).map(|q| q.label)
        } else {
            None
        };
        let (est_vram, est_kv) = if item_type == "model" {
            estimate_vram_and_kv(size, quant.as_deref())
        } else {
            (0.0, 0.0)
        };

        let mut badges = vec!["cross-hub".to_string()];
        if seeds > 0 {
            badges.push("swarm-seeded".into());
        }
        if seeds > 0 && seeds < 5 {
            badges.push("endangered".into());
        }

        let item_id = format!("{item_type}:{repo_id}");
        let variant_id = format!(
            "sf-{}",
            infohash_v1
                .as_deref()
                .unwrap_or(&repo_id)
                .chars()
                .take(16)
                .collect::<String>()
        );
        let summary = if site_names.is_empty() {
            "Swarm Finder cross-hub torrent swarm".into()
        } else {
            format!("Swarm Finder cross-hub swarm ({})", site_names.join(", "))
        };
        let formats_json = if item_type == "dataset" {
            r#"["parquet"]"#.to_string()
        } else if name.to_ascii_lowercase().contains("gguf") {
            r#"["gguf"]"#.to_string()
        } else {
            r#"["safetensors"]"#.to_string()
        };

        out.push(CatalogBundle {
            item: CatalogItem {
                id: item_id.clone(),
                item_type: item_type.clone(),
                slug: repo_id.to_ascii_lowercase().replace('/', "-"),
                org,
                name,
                category: if item_type == "dataset" { "dataset".into() } else { "llm".into() },
                repo_id,
                version: revision.chars().take(12).collect(),
                revision,
                family: "swarmfinder".into(),
                summary,
                license,
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json,
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "indexer_key".into(),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                tags_json: r#"["swarmfinder","cross-hub"]"#.into(),
                source_adapter: "swarmfinder".into(),
                release_ts: Utc::now().to_rfc3339(),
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
                infohash_v2: None,
                quant_label: quant,
                files_json: "[]".into(),
                size_bytes: size,
                est_vram_gb: est_vram,
                est_kv_gb_per_8k: est_kv,
                magnet_uri: magnet,
                magnet_v2_only: false,
                seeds,
                leechers: leeches,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "indexer_key".into(),
                packing_version: None,
                webseeds_json: serde_json::to_string(&torrent_urls).unwrap_or_else(|_| "[]".into()),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                trust_json: "{}".into(),
            }],
        });
    }
    Ok(out)
}

async fn fetch_swarmfinder_page(query: Option<&str>, page: usize) -> Result<Vec<CatalogBundle>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let mut req = client
        .get(SWARMFINDER_CATALOG_URL)
        .query(&[("page", page.max(1).to_string())]);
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
    parse_swarmfinder_catalog_json(&body)
}

pub async fn fetch_swarmfinder_catalog() -> Result<Vec<CatalogBundle>> {
    fetch_swarmfinder_page(None, 1).await
}

pub async fn search_swarmfinder(query: &str, limit: usize) -> Result<Vec<CatalogBundle>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = fetch_swarmfinder_page(Some(q), 1).await?;
    items.truncate(limit.max(1));
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_swarmfinder_catalog_items_and_sites() {
        let fixture = r#"{
            "items": [
                {
                    "reportedSeeds": 140,
                    "reportedLeechers": 59,
                    "repo": "unsloth/Qwen4-35B-A3B-GGUF",
                    "hash": "1b5b00e56814fdcbf01ef0823cf410dac6725d8b",
                    "magnet": "magnet:?xt=urn:btih:1b5b00e56814fdcbf01ef0823cf410dac6725d8b&dn=unsloth%2FQwen4-35B-A3B-GGUF",
                    "sizeBytes": 21500000000,
                    "sites": [
                        {
                            "site": "openface",
                            "license": "apache-2.0",
                            "torrentUrl": "https://openface.co/api/v1/repos/model/unsloth/Qwen4-35B-A3B-GGUF/torrent",
                            "revision": "3260a77d6f04"
                        }
                    ]
                }
            ]
        }"#;
        let bundles = parse_swarmfinder_catalog_json(fixture).unwrap();
        assert_eq!(bundles.len(), 1);
        let b = &bundles[0];
        assert_eq!(b.item.id, "model:unsloth/Qwen4-35B-A3B-GGUF");
        assert_eq!(b.item.source_adapter, "swarmfinder");
        assert_eq!(b.item.seeders, 140);
        assert_eq!(b.variants[0].leechers, 59);
        assert_eq!(b.variants[0].size_bytes, 21500000000);
        assert!(b.variants[0].webseeds_json.contains("openface.co/api/v1/repos/model"));
    }
}
