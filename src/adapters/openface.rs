use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use crate::quant::estimate_vram_and_kv;
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

pub const OPENFACE_STATS_URL: &str = "https://openface.co/api/v1/stats";
pub const OPENFACE_REPOS_URL: &str = "https://openface.co/api/v1/repos";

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

#[derive(Debug, Clone, Deserialize)]
struct OpenFaceReposResponse {
    #[serde(default)]
    items: Vec<OpenFaceRepoEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenFaceRepoEntry {
    manifest: OpenFaceManifest,
    #[serde(default)]
    seeder_count: Option<u32>,
    #[serde(default)]
    tracker_seeders: Option<u32>,
    #[serde(default)]
    tracker_leechers: Option<u32>,
    #[serde(default)]
    verified_org: Option<bool>,
    #[serde(default)]
    upstream_status: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenFaceManifest {
    repo_id: String,
    #[serde(default)]
    repo_type: Option<String>,
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    upstream_url: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    total_size_bytes: Option<u64>,
    #[serde(default)]
    infohash_v1: Option<String>,
    #[serde(default)]
    infohash_v2: Option<String>,
    #[serde(default)]
    magnet_uri: Option<String>,
    #[serde(default)]
    webseeds: Vec<String>,
    #[serde(default)]
    created_at: Option<String>,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn build_openface_magnet(
    magnet_uri: Option<String>,
    infohash_v1: Option<&str>,
    infohash_v2: Option<&str>,
    repo_id: &str,
) -> (String, bool) {
    if let Some(m) = non_empty(magnet_uri) {
        let v2_only = m.contains("urn:btmh:") && !m.contains("urn:btih:");
        return (m, v2_only);
    }
    if let Some(h1) = infohash_v1.map(str::trim).filter(|s| !s.is_empty()) {
        return (format!("magnet:?xt=urn:btih:{h1}&dn={}", repo_id.replace('/', "--")), false);
    }
    if let Some(h2) = infohash_v2.map(str::trim).filter(|s| !s.is_empty()) {
        return (format!("magnet:?xt=urn:btmh:1220{h2}&dn={}", repo_id.replace('/', "--")), true);
    }
    (String::new(), false)
}

pub fn parse_openface_repos_json(body: &str) -> Result<Vec<CatalogBundle>> {
    let resp: OpenFaceReposResponse =
        serde_json::from_str(body).map_err(|e| OmogError::Http(format!("openface parse: {e}")))?;
    let mut out = Vec::with_capacity(resp.items.len());
    for entry in resp.items {
        let m = entry.manifest;
        let repo_id = m.repo_id.trim().to_string();
        if repo_id.is_empty() {
            continue;
        }
        let item_type = match m.repo_type.as_deref().unwrap_or("model").to_ascii_lowercase().as_str() {
            "dataset" | "datasets" => "dataset".to_string(),
            _ => "model".to_string(),
        };
        let (org, name) = repo_id
            .split_once('/')
            .map(|(o, n)| (o.to_string(), n.to_string()))
            .unwrap_or_else(|| ("openface".into(), repo_id.clone()));

        let infohash_v1 = non_empty(m.infohash_v1);
        let infohash_v2 = non_empty(m.infohash_v2);
        let (magnet, magnet_v2_only) = build_openface_magnet(
            m.magnet_uri,
            infohash_v1.as_deref(),
            infohash_v2.as_deref(),
            &repo_id,
        );
        if magnet.is_empty() && infohash_v1.is_none() && infohash_v2.is_none() {
            continue;
        }

        let seeds = entry.seeder_count.or(entry.tracker_seeders).unwrap_or(0);
        let leeches = entry.tracker_leechers.unwrap_or(0);
        let size = m.total_size_bytes.unwrap_or(0);
        let verified = entry.verified_org.unwrap_or(false);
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

        let mut badges = vec!["mps-v1.1".to_string()];
        if verified {
            badges.push("upstream-signed".into());
        }
        if seeds > 0 {
            badges.push("swarm-seeded".into());
        }
        if seeds > 0 && seeds < 5 {
            badges.push("endangered".into());
        }
        if magnet_v2_only {
            badges.push("v2-only-unsupported".into());
        }

        let mut tags = vec!["openface".to_string()];
        for t in m.tags.into_iter().take(12) {
            if !tags.contains(&t) {
                tags.push(t);
            }
        }

        let upstream_url = non_empty(m.upstream_url).unwrap_or_else(|| {
            if item_type == "dataset" {
                format!("https://huggingface.co/datasets/{repo_id}")
            } else {
                format!("https://huggingface.co/{repo_id}")
            }
        });
        let revision = non_empty(m.revision).unwrap_or_else(|| "main".into());
        let release_ts = non_empty(m.created_at)
            .or_else(|| non_empty(entry.updated_at))
            .unwrap_or_else(|| Utc::now().to_rfc3339());
        let item_id = format!("{item_type}:{repo_id}");
        let variant_id = format!(
            "of-{}",
            infohash_v1
                .as_deref()
                .or(infohash_v2.as_deref())
                .unwrap_or(&repo_id)
                .chars()
                .take(16)
                .collect::<String>()
        );
        let trust_source = if verified { "verified_org" } else { "indexer_key" }.to_string();
        let summary = format!("OpenFace {item_type} archive · upstream: {upstream_url}");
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
                family: "openface".into(),
                summary,
                license: non_empty(m.license).unwrap_or_else(|| "UNKNOWN".into()),
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json,
                packages_json: "[]".into(),
                upstream_status: non_empty(entry.upstream_status).unwrap_or_else(|| "active".into()),
                trust_source: trust_source.clone(),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                tags_json: serde_json::to_string(&tags).unwrap_or_else(|_| r#"["openface"]"#.into()),
                source_adapter: "openface".into(),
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
                magnet_v2_only,
                seeds,
                leechers: leeches,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source,
                packing_version: None,
                webseeds_json: serde_json::to_string(&m.webseeds).unwrap_or_else(|_| "[]".into()),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                trust_json: "{}".into(),
            }],
        });
    }
    Ok(out)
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
    let (magnet, magnet_v2_only) = build_openface_magnet(
        rec.magnet,
        rec.infohash_v1.as_deref(),
        rec.infohash_v2.as_deref(),
        &rec.repo_id,
    );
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
            seeders: seeds,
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
            magnet_v2_only,
            seeds,
            leechers: rec.leechers.unwrap_or(0),
            has_pickle,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source,
            packing_version: None,
            webseeds_json: "[]".into(),
            badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
            trust_json: "{}".into(),
        }],
    })
}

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

async fn fetch_openface_repos_page(
    client: &reqwest::Client,
    repo_type: &str,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<CatalogBundle>> {
    let mut req = client.get(OPENFACE_REPOS_URL).query(&[
        ("type", repo_type.to_string()),
        ("limit", limit.clamp(1, 100).to_string()),
        ("slim", "1".to_string()),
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
    parse_openface_repos_json(&body)
}

/// Fetches OpenFace models AND datasets from /api/v1/repos?slim=1.
pub async fn fetch_openface_catalog() -> Result<Vec<CatalogBundle>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let (models_res, datasets_res) = tokio::join!(
        fetch_openface_repos_page(&client, "model", None, 100),
        fetch_openface_repos_page(&client, "dataset", None, 100),
    );
    let mut out = Vec::new();
    let mut errs = Vec::new();
    match models_res {
        Ok(m) => out.extend(m),
        Err(e) => errs.push(format!("models: {e}")),
    }
    match datasets_res {
        Ok(d) => out.extend(d),
        Err(e) => errs.push(format!("datasets: {e}")),
    }
    if out.is_empty() && !errs.is_empty() {
        return Err(OmogError::Http(errs.join("; ")));
    }
    Ok(out)
}

/// Targeted live search against OpenFace /api/v1/repos (covers models, datasets, or both).
pub async fn search_openface_repos(
    query: &str,
    item_type: Option<&str>,
    limit: usize,
) -> Result<Vec<CatalogBundle>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    match item_type.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("model") | Some("models") => fetch_openface_repos_page(&client, "model", Some(q), limit).await,
        Some("dataset") | Some("datasets") => fetch_openface_repos_page(&client, "dataset", Some(q), limit).await,
        _ => {
            let (m, d) = tokio::join!(
                fetch_openface_repos_page(&client, "model", Some(q), limit),
                fetch_openface_repos_page(&client, "dataset", Some(q), limit),
            );
            let mut out = Vec::new();
            if let Ok(items) = m {
                out.extend(items);
            }
            if let Ok(items) = d {
                out.extend(items);
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openface_repos_models_datasets_and_empty_magnet_fallback() {
        let fixture = r#"{
            "items": [
                {
                    "manifest": {
                        "repo_id": "mistralai/NemoChonk-2026-Flash-422BA24B-MXFP4",
                        "repo_type": "model",
                        "revision": "abc123456789",
                        "upstream_url": "https://huggingface.co/mistralai/NemoChonk-2026-Flash-422BA24B-MXFP4",
                        "license": "apache-2.0",
                        "tags": ["safetensors", "moe"],
                        "total_size_bytes": 210000000000,
                        "infohash_v1": "deadbeef0123456789abcdef0123456789abcdef",
                        "infohash_v2": "1111222233334444555566667777888899990000aaaabbbbccccddddeeeeffff",
                        "magnet_uri": "",
                        "webseeds": ["https://openface.co/ws/model/mistralai/NemoChonk/"],
                        "created_at": "2026-12-20T12:00:00Z"
                    },
                    "seeder_count": 9,
                    "tracker_leechers": 2,
                    "verified_org": true,
                    "upstream_status": "active"
                },
                {
                    "manifest": {
                        "repo_id": "cais/mmlu",
                        "repo_type": "dataset",
                        "revision": "def987654321",
                        "upstream_url": "https://huggingface.co/datasets/cais/mmlu",
                        "license": "mit",
                        "tags": ["benchmark"],
                        "total_size_bytes": 165000000,
                        "infohash_v1": "0123456789abcdef0123456789abcdef01234567",
                        "magnet_uri": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=cais--mmlu",
                        "webseeds": ["https://openface.co/ws/dataset/cais/mmlu/"],
                        "created_at": "2026-11-10T08:00:00Z"
                    },
                    "seeder_count": 4,
                    "tracker_leechers": 1,
                    "verified_org": false
                }
            ]
        }"#;

        let bundles = parse_openface_repos_json(fixture).unwrap();
        assert_eq!(bundles.len(), 2);

        let m = &bundles[0];
        assert_eq!(m.item.item_type, "model");
        assert_eq!(m.item.source_adapter, "openface");
        assert_eq!(m.item.seeders, 9);
        assert_eq!(m.item.release_ts, "2026-12-20T12:00:00Z");
        assert!(m.variants[0].magnet_uri.starts_with("magnet:?xt=urn:btih:deadbeef0123456789abcdef0123456789abcdef"));
        assert!(!m.variants[0].magnet_v2_only);
        assert!(m.variants[0].webseeds_json.contains("openface.co/ws/model"));

        let d = &bundles[1];
        assert_eq!(d.item.item_type, "dataset");
        assert_eq!(d.item.id, "dataset:cais/mmlu");
        assert_eq!(d.item.seeders, 4);
        assert!(d.variants[0].magnet_uri.contains("urn:btih:0123456789abcdef"));
    }
}
