use crate::adapters::{CatalogBundle, SyncSummary};
use crate::db::{CatalogItem, Database, VariantRecord};
use crate::error::{OmogError, Result};
use crate::quant::estimate_vram_and_kv;
use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

pub const NOSTRFACE_STATS_URL: &str = "https://nostrface.co/api/stats.json";
pub const NOSTRFACE_CATALOG_INDEX_URL: &str = "https://nostrface.co/api/catalog-index.json";
pub const NOSTRFACE_PATCHES_URL: &str = "https://nostrface.co/api/patches.json";
pub const NOSTRFACE_RSS_URL: &str = "https://nostrface.co/feed.xml";
pub const NOSTRFACE_TORZNAB_URL: &str = "https://nostrface.co/api/torznab";
/// Verified live NostrFace relays (relay.nostrface.co UK timed out Dec 24, 2026).
pub const NOSTRFACE_RELAYS: &[&str] = &[
    "wss://relay2.nostrface.co",
    "wss://relay3.nostrface.co",
];
pub const NOSTRFACE_CACHE_KV_KEY: &str = "nostrface_cache_v1";

pub const NOSTRFACE_DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.nostrface.co:6969/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NostrFaceCacheState {
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub generated_at: Option<i64>,
    #[serde(default)]
    pub total_archives: Option<u64>,
    #[serde(default)]
    pub fetched_at: Option<i64>,
}

impl NostrFaceCacheState {
    pub fn is_unchanged(&self, generated_at: Option<i64>) -> bool {
        matches!((self.generated_at, generated_at), (Some(a), Some(b)) if a == b)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NostrFaceStatsPayload {
    #[serde(default)]
    pub generated_at: Option<i64>,
    #[serde(default)]
    pub total_archives: Option<u64>,
    #[serde(default)]
    pub models: Option<u64>,
    #[serde(default)]
    pub datasets: Option<u64>,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub seeders: Option<u64>,
    #[serde(default)]
    pub leechers: Option<u64>,
    #[serde(default)]
    pub endangered: Option<u64>,
    #[serde(default)]
    pub verified_count: Option<u64>,
    #[serde(default)]
    pub archives: Vec<NostrFaceArchive>,
    #[serde(default)]
    pub top_archives: Vec<NostrFaceArchive>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NostrFaceArchive {
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, rename = "type")]
    pub archive_type: Option<String>,
    #[serde(default)]
    pub info_hash_hex: Option<String>,
    #[serde(default)]
    pub info_hash_v2: Option<String>,
    #[serde(default)]
    pub oap_content_id: Option<String>,
    #[serde(default)]
    pub total_size: Option<u64>,
    #[serde(default)]
    pub formats: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub architecture: Option<String>,
    #[serde(default)]
    pub quantization: Option<String>,
    #[serde(default)]
    pub params: Option<String>,
    #[serde(default)]
    pub base_model: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub pubkey: Option<String>,
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub hashes_published: Option<bool>,
    #[serde(default)]
    pub files_count: Option<u64>,
    #[serde(default)]
    pub seeders: Option<u32>,
    #[serde(default)]
    pub leechers: Option<u32>,
    #[serde(default)]
    pub likes: Option<u32>,
    #[serde(default)]
    pub hf_likes: Option<u32>,
    #[serde(default)]
    pub trending_score: Option<f32>,
    #[serde(default)]
    pub completed: Option<u64>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ParsedNostrFaceStats {
    pub generated_at: Option<i64>,
    pub total_archives: usize,
    pub total_models: usize,
    pub total_datasets: usize,
    pub trending_items: usize,
    pub vram_tagged_items: usize,
    pub bundles: Vec<CatalogBundle>,
}

#[derive(Debug, Clone)]
pub enum FetchOutcome {
    NotModified {
        source: String,
        cached_archives: u64,
    },
    Updated {
        source: String,
        parsed: ParsedNostrFaceStats,
        cache: NostrFaceCacheState,
        notes: Vec<String>,
    },
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

pub fn build_nostrface_magnet(
    ih1: Option<&str>,
    ih2: Option<&str>,
    display_name: &str,
    total_size: u64,
) -> String {
    let mut parts = Vec::new();
    if let Some(h1) = ih1.filter(|s| !s.is_empty()) {
        parts.push(format!("xt=urn:btih:{}", h1.to_ascii_lowercase()));
    }
    if let Some(h2) = ih2.filter(|s| !s.is_empty()) {
        parts.push(format!("xt=urn:btmh:1220{}", h2.to_ascii_lowercase()));
    }
    if !display_name.is_empty() {
        parts.push(format!("dn={}", percent_encode_component(display_name)));
    }
    if total_size > 0 {
        parts.push(format!("xl={total_size}"));
    }
    for tr in NOSTRFACE_DEFAULT_TRACKERS {
        parts.push(format!("tr={}", percent_encode_component(tr)));
    }
    format!("magnet:?{}", parts.join("&"))
}

fn fmt_human_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.1} GB", bytes as f64 / GIB)
    } else if bytes as f64 >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else if bytes > 0 {
        format!("{} KB", (bytes / 1024).max(1))
    } else {
        String::new()
    }
}

fn infer_category(item_type: &str, model_id: &str, arch: Option<&str>) -> String {
    if item_type == "dataset" {
        return "dataset".to_string();
    }
    let hay = format!(
        "{} {}",
        model_id.to_ascii_lowercase(),
        arch.unwrap_or("").to_ascii_lowercase()
    );
    if hay.contains("flux")
        || hay.contains("diffusion")
        || hay.contains("sdxl")
        || hay.contains("wan2")
        || hay.contains("image")
        || hay.contains("video")
    {
        "image".to_string()
    } else if hay.contains("whisper")
        || hay.contains("kokoro")
        || hay.contains("tts")
        || hay.contains("audio")
        || hay.contains("speech")
    {
        "audio".to_string()
    } else if hay.contains("embed") || hay.contains("rerank") || hay.contains("bge-") {
        "embeddings".to_string()
    } else if hay.contains("vl") || hay.contains("vision") || hay.contains("ocr") {
        "vision".to_string()
    } else {
        "llm".to_string()
    }
}

fn unix_to_rfc3339(ts: Option<i64>) -> String {
    ts.and_then(|s| Utc.timestamp_opt(s, 0).single())
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| Utc::now().to_rfc3339())
}

fn slugify(raw: &str) -> String {
    raw.to_ascii_lowercase()
        .replace(|c: char| !c.is_ascii_alphanumeric(), "-")
}

/// Parses NostrFace v0.6.0 https://nostrface.co/api/stats.json into grouped CatalogBundles.
/// Archives sharing (item_type, modelId) are grouped into one CatalogItem with multiple VariantRecords.
pub fn parse_nostrface_stats(json_str: &str, limit: Option<usize>) -> Result<ParsedNostrFaceStats> {
    let payload: NostrFaceStatsPayload = serde_json::from_str(json_str)
        .map_err(|e| OmogError::Http(format!("invalid NostrFace stats.json: {e}")))?;

    let source_archives = if !payload.archives.is_empty() {
        payload.archives
    } else {
        payload.top_archives
    };

    let mut grouped: BTreeMap<(String, String), Vec<NostrFaceArchive>> = BTreeMap::new();
    let mut archive_count = 0usize;

    for arch in source_archives {
        if let Some(max) = limit
            && archive_count >= max
        {
            break;
        }
        let ih1 = arch
            .info_hash_hex
            .as_deref()
            .map(str::trim)
            .filter(|s| s.len() >= 32);
        let ih2 = arch
            .info_hash_v2
            .as_deref()
            .map(str::trim)
            .filter(|s| s.len() >= 32);
        if ih1.is_none() && ih2.is_none() {
            continue;
        }

        let item_type = match arch
            .archive_type
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("dataset") => "dataset".to_string(),
            _ => "model".to_string(),
        };

        let raw_id = arch
            .model_id
            .as_deref()
            .or(arch.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown");

        let repo_id = if raw_id.contains('/') {
            raw_id.to_string()
        } else {
            format!("nostrface/{raw_id}")
        };

        grouped.entry((item_type, repo_id)).or_default().push(arch);
        archive_count += 1;
    }

    let mut bundles = Vec::with_capacity(grouped.len());
    let mut total_models = 0usize;
    let mut total_datasets = 0usize;
    let mut trending_items = 0usize;
    let mut vram_tagged_items = 0usize;

    for ((item_type, repo_id), group) in grouped {
        if item_type == "dataset" {
            total_datasets += 1;
        } else {
            total_models += 1;
        }

        let (org, name) = if let Some((o, n)) = repo_id.split_once('/') {
            (o.trim().to_string(), n.trim().to_string())
        } else {
            ("nostrface".to_string(), repo_id.clone())
        };
        let slug = slugify(&repo_id);
        let item_id = format!("{item_type}:{repo_id}");

        let mut variants = Vec::with_capacity(group.len());
        let mut formats_set: BTreeSet<String> = BTreeSet::new();
        let mut tags_set: BTreeSet<String> = BTreeSet::new();
        tags_set.insert("nostrface".to_string());
        tags_set.insert("mps-v1.1".to_string());

        let mut best_seeders: u32 = 0;
        let mut best_likes: u32 = 0;
        let mut best_hf_likes: u32 = 0;
        let mut best_trending: f32 = 0.0;
        let mut latest_created: Option<i64> = None;
        let mut best_license: Option<String> = None;
        let mut best_arch: Option<String> = None;
        let mut best_params: Option<String> = None;
        let mut best_revision: Option<String> = None;
        let mut any_verified = false;
        let mut any_v2_only = false;
        let mut min_vram_positive: Option<f32> = None;
        let mut smallest_size: Option<u64> = None;

        for a in &group {
            let ih1 = a
                .info_hash_hex
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| s.len() >= 32);
            let ih2 = a
                .info_hash_v2
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| s.len() >= 32);
            let is_v2_only = ih1.is_none() && ih2.is_some();
            if is_v2_only {
                any_v2_only = true;
            }

            let size_bytes = a.total_size.unwrap_or(0);
            if size_bytes > 0 {
                smallest_size = Some(match smallest_size {
                    Some(prev) => prev.min(size_bytes),
                    None => size_bytes,
                });
            }

            let quant = a
                .quantization
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    a.title
                        .as_deref()
                        .and_then(crate::quant::parse_quant_label)
                        .map(|q| q.label)
                });

            let (est_vram, est_kv) = if item_type == "dataset" || size_bytes == 0 {
                (0.0, 0.0)
            } else {
                estimate_vram_and_kv(size_bytes, quant.as_deref())
            };

            if est_vram > 0.0 {
                min_vram_positive = Some(match min_vram_positive {
                    Some(prev) => prev.min(est_vram),
                    None => est_vram,
                });
            }

            let seeds = a.seeders.unwrap_or(0);
            let leechers = a.leechers.unwrap_or(0);
            let likes = a.likes.unwrap_or(0);
            let hf_likes = a.hf_likes.unwrap_or(0);
            let trending = a.trending_score.unwrap_or(0.0);
            let hashes_pub = a.hashes_published.unwrap_or(false);

            best_seeders = best_seeders.max(seeds);
            best_likes = best_likes.max(likes);
            best_hf_likes = best_hf_likes.max(hf_likes);
            if trending > best_trending {
                best_trending = trending;
            }
            if hashes_pub {
                any_verified = true;
            }
            if let Some(ts) = a.created_at {
                latest_created = Some(match latest_created {
                    Some(prev) => prev.max(ts),
                    None => ts,
                });
            }
            if best_license.is_none() {
                best_license = a
                    .license
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            if best_arch.is_none() {
                best_arch = a
                    .architecture
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            if best_params.is_none() {
                best_params = a
                    .params
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            if best_revision.is_none() {
                best_revision = a
                    .revision
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }

            for f in &a.formats {
                let norm = f.trim().to_ascii_lowercase();
                if !norm.is_empty() {
                    formats_set.insert(norm.clone());
                    tags_set.insert(norm);
                }
            }
            if let Some(ref q) = quant {
                tags_set.insert(q.to_ascii_lowercase());
            }

            let display_name = a
                .title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&repo_id);
            let magnet_uri = build_nostrface_magnet(
                ih1.as_deref(),
                ih2.as_deref(),
                display_name,
                size_bytes,
            );

            let mut v_badges = vec!["mps-v1.1".to_string()];
            if hashes_pub {
                v_badges.push("sha256-manifest".into());
            }
            if is_v2_only {
                v_badges.push("v2-only-unsupported".into());
            }
            if seeds < 5 {
                v_badges.push("endangered".into());
            }

            let hash_key = ih1
                .as_deref()
                .or(ih2.as_deref())
                .unwrap_or(&slug)
                .chars()
                .take(16)
                .collect::<String>();
            let variant_id = format!("nf-{hash_key}");

            let trust_json = serde_json::json!({
                "signed_by": "nostr_kind_2003",
                "packing": "mps-1.1",
                "pubkey": a.pubkey,
                "event_id": a.event_id,
                "hashes_published": hashes_pub,
                "oap_content_id": a.oap_content_id,
                "files_count": a.files_count,
                "likes": likes,
                "hf_likes": hf_likes,
                "trending_score": trending,
            })
            .to_string();

            variants.push(VariantRecord {
                id: variant_id,
                item_id: item_id.clone(),
                infohash_v1: ih1,
                infohash_v2: ih2,
                quant_label: quant,
                files_json: "[]".into(),
                size_bytes,
                est_vram_gb: est_vram,
                est_kv_gb_per_8k: est_kv,
                magnet_uri,
                magnet_v2_only: is_v2_only,
                seeds,
                leechers,
                has_pickle: a
                    .formats
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case("pytorch") || f.eq_ignore_ascii_case("pickle")),
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: if hashes_pub {
                    "nostr_sha256".into()
                } else {
                    "indexer_key".into()
                },
                packing_version: Some("mps-1.1".into()),
                webseeds_json: "[]".into(),
                badges_json: serde_json::to_string(&v_badges).unwrap_or_else(|_| "[]".into()),
                trust_json,
            });
        }

        if let Some(ref arch) = best_arch {
            tags_set.insert(arch.to_ascii_lowercase());
        }
        if let Some(ref params) = best_params {
            tags_set.insert(params.to_ascii_lowercase());
        }
        if best_trending > 0.0 {
            tags_set.insert("trending".to_string());
            trending_items += 1;
        }

        let min_vram_gb = min_vram_positive.unwrap_or(0.0);
        if min_vram_gb > 0.0 {
            vram_tagged_items += 1;
        }

        let mut item_badges = vec!["mps-v1.1".to_string()];
        if any_verified {
            item_badges.push("sha256-manifest".into());
        }
        if best_trending > 0.0 {
            item_badges.push("trending".into());
        }
        if best_seeders < 5 {
            item_badges.push("endangered".into());
        }
        if any_v2_only {
            item_badges.push("v2-only-unsupported".into());
        }

        let formats_vec: Vec<String> = if formats_set.is_empty() {
            vec!["safetensors".to_string()]
        } else {
            formats_set.into_iter().collect()
        };
        let tags_vec: Vec<String> = tags_set.into_iter().collect();

        let mut summary_parts: Vec<String> = Vec::new();
        if let Some(ref p) = best_params {
            summary_parts.push(p.clone());
        }
        if let Some(ref ar) = best_arch {
            summary_parts.push(ar.clone());
        }
        if !formats_vec.is_empty() {
            summary_parts.push(formats_vec.join("/"));
        }
        if let Some(sz) = smallest_size {
            let h = fmt_human_bytes(sz);
            if !h.is_empty() {
                summary_parts.push(if variants.len() > 1 {
                    format!("from {h} ({} swarms)", variants.len())
                } else {
                    h
                });
            }
        }
        if best_seeders > 0 {
            summary_parts.push(format!("{best_seeders} seeds"));
        }
        if best_hf_likes > 0 {
            summary_parts.push(format!("{best_hf_likes} HF likes"));
        }
        if best_likes > 0 {
            summary_parts.push(format!("{best_likes} NF likes"));
        }
        let summary = if summary_parts.is_empty() {
            "Indexed via NostrFace v0.6.0 API".to_string()
        } else {
            summary_parts.join(" · ")
        };

        let category = infer_category(&item_type, &repo_id, best_arch.as_deref());
        let family = best_arch.unwrap_or_else(|| org.clone());

        let item = CatalogItem {
            id: item_id,
            item_type,
            slug,
            org,
            name,
            category,
            repo_id,
            version: best_revision
                .as_deref()
                .map(|r| r.chars().take(12).collect())
                .unwrap_or_else(|| "main".into()),
            revision: best_revision.unwrap_or_else(|| "main".into()),
            family,
            summary,
            license: best_license.unwrap_or_else(|| "UNKNOWN".into()),
            platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
            formats_json: serde_json::to_string(&formats_vec).unwrap_or_else(|_| "[]".into()),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: if any_verified {
                "nostr_sha256".into()
            } else {
                "indexer_key".into()
            },
            badges_json: serde_json::to_string(&item_badges).unwrap_or_else(|_| "[]".into()),
            tags_json: serde_json::to_string(&tags_vec).unwrap_or_else(|_| "[]".into()),
            source_adapter: "nostrface".into(),
            release_ts: unix_to_rfc3339(latest_created),
            min_vram_gb,
            vetting_status: "vetted".into(),
            likes: best_likes,
            hf_likes: best_hf_likes,
            trending_score: best_trending,
            seeders: best_seeders,
        };

        bundles.push(CatalogBundle { item, variants });
    }

    Ok(ParsedNostrFaceStats {
        generated_at: payload.generated_at,
        total_archives: archive_count,
        total_models,
        total_datasets,
        trending_items,
        vram_tagged_items,
        bundles,
    })
}

fn extract_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    let raw = block[start..end].trim();
    let cleaned = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(raw)
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    Some(cleaned)
}

fn extract_magnet(block: &str) -> Option<String> {
    let start = block.find("magnet:?")?;
    let rest = &block[start..];
    let end = rest
        .find(|c: char| c == '"' || c == '\'' || c == '<' || c.is_whitespace())
        .unwrap_or(rest.len());
    Some(rest[..end].replace("&amp;", "&"))
}

fn extract_btih(magnet: &str) -> Option<String> {
    let marker = "urn:btih:";
    let pos = magnet.find(marker)? + marker.len();
    let rest = &magnet[pos..];
    let end = rest.find('&').unwrap_or(rest.len());
    let hash = rest[..end].trim();
    if hash.len() >= 32 {
        Some(hash.to_ascii_lowercase())
    } else {
        None
    }
}

fn extract_btmh(magnet: &str) -> Option<String> {
    let marker = "urn:btmh:1220";
    let pos = magnet.find(marker)? + marker.len();
    let rest = &magnet[pos..];
    let end = rest.find('&').unwrap_or(rest.len());
    let hash = rest[..end].trim();
    if hash.len() >= 32 {
        Some(hash.to_ascii_lowercase())
    } else {
        None
    }
}

/// Fallback RSS parser for https://nostrface.co/feed.xml when stats.json is unavailable.
pub fn parse_nostrface_rss(xml: &str, limit: usize) -> Vec<CatalogBundle> {
    let mut bundles = Vec::new();
    for chunk in xml.split("<item>").skip(1) {
        if bundles.len() >= limit {
            break;
        }
        let item_xml = chunk.split("</item>").next().unwrap_or(chunk);
        let title = match extract_tag(item_xml, "title") {
            Some(t) if !t.is_empty() => t,
            _ => continue,
        };
        let desc = extract_tag(item_xml, "description").unwrap_or_default();
        let magnet = extract_magnet(item_xml).or_else(|| extract_magnet(&desc));
        let magnet_uri = match magnet {
            Some(m) => m,
            None => continue,
        };
        let ih1 = extract_btih(&magnet_uri);
        let ih2 = extract_btmh(&magnet_uri);
        let is_v2_only = ih1.is_none() && ih2.is_some();

        let (org, name) = if let Some((o, n)) = title.split_once('/') {
            (o.trim().to_string(), n.trim().to_string())
        } else {
            ("nostrface".to_string(), title.clone())
        };
        let slug = slugify(&title);
        let is_dataset = title.to_ascii_lowercase().contains("dataset")
            || desc.to_ascii_lowercase().contains("dataset");
        let item_type = if is_dataset { "dataset" } else { "model" }.to_string();
        let quant = crate::quant::parse_quant_label(&title).map(|q| q.label);
        let (est_vram, est_kv) = if is_dataset {
            (0.0, 0.0)
        } else {
            estimate_vram_and_kv(4_000_000_000, quant.as_deref())
        };

        let mut badges = vec!["mps-v1.1".to_string()];
        if is_v2_only {
            badges.push("v2-only-unsupported".into());
        }

        let item_id = format!("{item_type}:{org}/{name}");
        let variant_id = format!(
            "nf-{}",
            ih1.as_deref()
                .or(ih2.as_deref())
                .unwrap_or(&slug)
                .chars()
                .take(16)
                .collect::<String>()
        );

        let item = CatalogItem {
            id: item_id.clone(),
            item_type,
            slug,
            org: org.clone(),
            name: name.clone(),
            category: if is_dataset { "dataset" } else { "llm" }.into(),
            repo_id: format!("{org}/{name}"),
            version: "main".into(),
            revision: "main".into(),
            family: org,
            summary: if desc.is_empty() {
                "Indexed via NostrFace RSS fallback (Model Packing Standard v1.1)".into()
            } else {
                desc.chars().take(240).collect()
            },
            license: "UNKNOWN".into(),
            platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
            formats_json: r#"["gguf"]"#.into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "indexer_key".into(),
            badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
            tags_json: r#"["nostrface","mps-v1.1"]"#.into(),
            source_adapter: "nostrface".into(),
            release_ts: Utc::now().to_rfc3339(),
            min_vram_gb: est_vram,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        };

        let variant = VariantRecord {
            id: variant_id,
            item_id,
            infohash_v1: ih1,
            infohash_v2: ih2,
            quant_label: quant,
            files_json: "[]".into(),
            size_bytes: 0,
            est_vram_gb: est_vram,
            est_kv_gb_per_8k: est_kv,
            magnet_uri,
            magnet_v2_only: is_v2_only,
            seeds: 0,
            leechers: 0,
            has_pickle: false,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source: "indexer_key".into(),
            packing_version: Some("mps-1.1".into()),
            webseeds_json: "[]".into(),
            badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
            trust_json: r#"{"signed_by":"indexer_key","packing":"mps-1.1"}"#.into(),
        };

        bundles.push(CatalogBundle {
            item,
            variants: vec![variant],
        });
    }
    bundles
}

/// Live read-only NostrFace v0.6.0 metadata poll (stats.json with conditional caching,
/// automatic fallback to feed.xml RSS on failure; zero torrent/file downloads).
pub async fn fetch_nostrface_catalog(
    cache: Option<&NostrFaceCacheState>,
    existing_count: usize,
    limit: Option<usize>,
) -> Result<FetchOutcome> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;

    let mut req = client.get(NOSTRFACE_STATS_URL);
    if existing_count > 0
        && let Some(c) = cache
    {
        if let Some(ref etag) = c.etag {
            req = req.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        if let Some(ref lm) = c.last_modified {
            req = req.header(reqwest::header::IF_MODIFIED_SINCE, lm);
        }
    }

    match req.send().await {
        Ok(resp) if resp.status() == reqwest::StatusCode::NOT_MODIFIED => {
            Ok(FetchOutcome::NotModified {
                source: NOSTRFACE_STATS_URL.into(),
                cached_archives: cache.and_then(|c| c.total_archives).unwrap_or(0),
            })
        }
        Ok(resp) if resp.status().is_success() => {
            let etag = resp
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let last_modified = resp
                .headers()
                .get(reqwest::header::LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);

            match resp.text().await {
                Ok(body) => match parse_nostrface_stats(&body, limit) {
                    Ok(parsed) => {
                        if existing_count > 0
                            && let Some(c) = cache
                            && c.is_unchanged(parsed.generated_at)
                        {
                            return Ok(FetchOutcome::NotModified {
                                source: NOSTRFACE_STATS_URL.into(),
                                cached_archives: parsed.total_archives as u64,
                            });
                        }
                        let new_cache = NostrFaceCacheState {
                            etag,
                            last_modified,
                            generated_at: parsed.generated_at,
                            total_archives: Some(parsed.total_archives as u64),
                            fetched_at: Some(Utc::now().timestamp()),
                        };
                        let note = format!(
                            "Polled {} (v0.6.0 API: {} archives -> {} catalog items: {} models, {} datasets, {} trending, {} VRAM-tagged)",
                            NOSTRFACE_STATS_URL,
                            parsed.total_archives,
                            parsed.bundles.len(),
                            parsed.total_models,
                            parsed.total_datasets,
                            parsed.trending_items,
                            parsed.vram_tagged_items,
                        );
                        Ok(FetchOutcome::Updated {
                            source: NOSTRFACE_STATS_URL.into(),
                            parsed,
                            cache: new_cache,
                            notes: vec![note],
                        })
                    }
                    Err(parse_err) => {
                        fetch_rss_fallback(&client, limit, format!("stats.json parse failed ({parse_err})")).await
                    }
                },
                Err(read_err) => {
                    fetch_rss_fallback(&client, limit, format!("stats.json body read failed ({read_err})")).await
                }
            }
        }
        Ok(resp) => {
            let status = resp.status();
            fetch_rss_fallback(&client, limit, format!("stats.json HTTP {status}")).await
        }
        Err(net_err) => {
            fetch_rss_fallback(&client, limit, format!("stats.json network error ({net_err})")).await
        }
    }
}

async fn fetch_rss_fallback(
    client: &reqwest::Client,
    limit: Option<usize>,
    reason: String,
) -> Result<FetchOutcome> {
    let xml = client
        .get(NOSTRFACE_RSS_URL)
        .send()
        .await
        .map_err(|e| OmogError::Http(format!("{reason}; RSS fallback failed: {e}")))?
        .error_for_status()
        .map_err(|e| OmogError::Http(format!("{reason}; RSS fallback HTTP error: {e}")))?
        .text()
        .await
        .map_err(|e| OmogError::Http(format!("{reason}; RSS fallback body error: {e}")))?;

    let bundles = parse_nostrface_rss(&xml, limit.unwrap_or(100));
    let total_models = bundles.iter().filter(|b| b.item.item_type == "model").count();
    let total_datasets = bundles.iter().filter(|b| b.item.item_type == "dataset").count();
    let vram_tagged_items = bundles.iter().filter(|b| b.item.min_vram_gb > 0.0).count();
    let total_archives: usize = bundles.iter().map(|b| b.variants.len()).sum();

    Ok(FetchOutcome::Updated {
        source: NOSTRFACE_RSS_URL.into(),
        parsed: ParsedNostrFaceStats {
            generated_at: None,
            total_archives,
            total_models,
            total_datasets,
            trending_items: 0,
            vram_tagged_items,
            bundles,
        },
        cache: NostrFaceCacheState {
            fetched_at: Some(Utc::now().timestamp()),
            total_archives: Some(total_archives as u64),
            ..Default::default()
        },
        notes: vec![format!(
            "Fallback to {NOSTRFACE_RSS_URL} ({reason}); indexed {total_archives} RSS items"
        )],
    })
}

/// Syncs NostrFace v0.6.0 catalog into SQLite with conditional cache state in omog_kv
/// and transactional batch upsert.
pub async fn sync_nostrface(db: &Database) -> SyncSummary {
    let cached: Option<NostrFaceCacheState> = db
        .get_kv(NOSTRFACE_CACHE_KV_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let existing = db.count_catalog_by_adapter("nostrface").unwrap_or(0);

    match fetch_nostrface_catalog(cached.as_ref(), existing, None).await {
        Ok(FetchOutcome::NotModified {
            source,
            cached_archives,
        }) => SyncSummary {
            adapter: "nostrface".into(),
            fetched_items: 0,
            merged_swarms: 0,
            notes: vec![format!(
                "{source} unchanged (cache hit; {cached_archives} archives already indexed across {existing} catalog items)"
            )],
        },
        Ok(FetchOutcome::Updated {
            parsed,
            cache,
            notes,
            ..
        }) => match db.upsert_catalog_bundles(&parsed.bundles) {
            Ok((upserted, merged)) => {
                if let Ok(raw) = serde_json::to_string(&cache) {
                    let _ = db.set_kv(NOSTRFACE_CACHE_KV_KEY, &raw);
                }
                SyncSummary {
                    adapter: "nostrface".into(),
                    fetched_items: upserted,
                    merged_swarms: merged,
                    notes,
                }
            }
            Err(e) => SyncSummary {
                adapter: "nostrface".into(),
                fetched_items: 0,
                merged_swarms: 0,
                notes: vec![format!("DB upsert error: {e}")],
            },
        },
        Err(e) => SyncSummary {
            adapter: "nostrface".into(),
            fetched_items: 0,
            merged_swarms: 0,
            notes: vec![format!("Poll error: {e}")],
        },
    }
}

/// Legacy compatibility helper: fetches NostrFace catalog items (prefers v0.6.0 API, falls back to RSS).
pub async fn fetch_nostrface_drops(limit: usize) -> Result<Vec<CatalogBundle>> {
    match fetch_nostrface_catalog(None, 0, Some(limit)).await? {
        FetchOutcome::Updated { parsed, .. } => Ok(parsed.bundles),
        FetchOutcome::NotModified { .. } => Ok(Vec::new()),
    }
}


fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(
        block[start..end]
            .trim()
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\""),
    )
}

fn extract_torznab_attr(block: &str, name: &str) -> Option<String> {
    let needle = format!(r#"name="{name}""#);
    let pos = block.find(&needle)?;
    let tail = &block[pos..];
    let end = tail.find('>')?;
    let tag = &tail[..end];
    let vpos = tag.find(r#"value=""#)? + 7;
    let vrest = &tag[vpos..];
    let vend = vrest.find('"')?;
    Some(vrest[..vend].replace("&amp;", "&"))
}

pub fn parse_nostrface_torznab_xml(xml: &str, default_type: &str) -> Vec<CatalogBundle> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = xml[from..].find("<item>") {
        let start = from + rel;
        let Some(end_rel) = xml[start..].find("</item>") else { break };
        let block = &xml[start..start + end_rel + 7];
        from = start + end_rel + 7;

        let title = extract_xml_tag(block, "title").unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let magnet = extract_torznab_attr(block, "magneturl")
            .or_else(|| extract_xml_tag(block, "link").filter(|u| u.starts_with("magnet:")))
            .unwrap_or_default();
        if magnet.is_empty() {
            continue;
        }
        let infohash_v1 = extract_torznab_attr(block, "infohash")
            .map(|h| h.to_ascii_lowercase())
            .filter(|h| !h.is_empty());
        let seeders = extract_torznab_attr(block, "seeders")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let peers = extract_torznab_attr(block, "peers")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(seeders);
        let leechers = peers.saturating_sub(seeders);
        let size_bytes = extract_xml_tag(block, "size")
            .or_else(|| extract_torznab_attr(block, "size"))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let cat = extract_torznab_attr(block, "category").unwrap_or_default();
        let item_type = if cat == "8020" || default_type == "dataset" {
            "dataset".to_string()
        } else {
            "model".to_string()
        };

        let (org, name) = title
            .split_once('/')
            .map(|(o, n)| (o.to_string(), n.to_string()))
            .unwrap_or_else(|| ("nostrface".into(), title.clone()));
        let quant = if item_type == "model" {
            crate::quant::parse_quant_label(&name).map(|q| q.label)
        } else {
            None
        };
        let (est_vram, est_kv) = if item_type == "model" {
            crate::quant::estimate_vram_and_kv(size_bytes, quant.as_deref())
        } else {
            (0.0, 0.0)
        };
        let mut badges = vec!["nostr-verified".to_string()];
        if seeders > 0 {
            badges.push("swarm-seeded".into());
        }
        if seeders > 0 && seeders < 5 {
            badges.push("endangered".into());
        }
        let item_id = format!("{item_type}:{title}");
        let variant_id = format!(
            "nf-{}",
            infohash_v1
                .as_deref()
                .unwrap_or(&title)
                .chars()
                .take(16)
                .collect::<String>()
        );

        out.push(CatalogBundle {
            item: CatalogItem {
                id: item_id.clone(),
                item_type: item_type.clone(),
                slug: title.to_ascii_lowercase().replace('/', "-"),
                org,
                name,
                category: if item_type == "dataset" { "dataset".into() } else { "llm".into() },
                repo_id: title,
                version: "main".into(),
                revision: "main".into(),
                family: "nostrface".into(),
                summary: "NostrFace Torznab swarm".into(),
                license: "UNKNOWN".into(),
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json: if item_type == "dataset" {
                    r#"["parquet"]"#.into()
                } else {
                    r#"["safetensors"]"#.into()
                },
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "indexer_key".into(),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                tags_json: r#"["nostrface","torznab"]"#.into(),
                source_adapter: "nostrface".into(),
                release_ts: Utc::now().to_rfc3339(),
                min_vram_gb: est_vram,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders,
            },
            variants: vec![VariantRecord {
                id: variant_id,
                item_id,
                infohash_v1,
                infohash_v2: None,
                quant_label: quant,
                files_json: "[]".into(),
                size_bytes,
                est_vram_gb: est_vram,
                est_kv_gb_per_8k: est_kv,
                magnet_uri: magnet,
                magnet_v2_only: false,
                seeds: seeders,
                leechers,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "indexer_key".into(),
                packing_version: None,
                webseeds_json: "[]".into(),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                trust_json: "{}".into(),
            }],
        });
    }
    out
}

/// Targeted live search against NostrFace Torznab (/api/torznab?t=search&q=...).
pub async fn search_nostrface_torznab(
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
    let (cat, default_type) = match item_type.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("model") | Some("models") => (Some("8010"), "model"),
        Some("dataset") | Some("datasets") => (Some("8020"), "dataset"),
        _ => (None, "model"),
    };
    let mut req = client.get(NOSTRFACE_TORZNAB_URL).query(&[
        ("t", "search"),
        ("q", q),
        ("limit", &limit.clamp(1, 50).to_string()),
    ]);
    if let Some(c) = cat {
        req = req.query(&[("cat", c)]);
    }
    let xml = req
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .text()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;
    Ok(parse_nostrface_torznab_xml(&xml, default_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_V060_STATS_JSON: &str = r#"{
        "generatedAt": 1797990090,
        "totalArchives": 4,
        "models": 3,
        "datasets": 1,
        "totalBytes": 200000000000,
        "seeders": 300,
        "leechers": 40,
        "endangered": 1,
        "verifiedCount": 3,
        "archives": [
            {
                "modelId": "mistralai/NemoChonk-Nano-95B-A7B-Preview",
                "title": "NemoChonk.2026.Nano.95BA7B.MXFP4-MiSTRAL",
                "type": "model",
                "infoHashHex": "2300356313d680587c85537f8f58f04e8ef73f67",
                "infoHashV2": "5b5f197275260be2f2d8eaebf597c633714d5bcc17a4944f00de0e1416455148",
                "totalSize": 63329304190,
                "formats": ["safetensors"],
                "license": "apache-2.0",
                "architecture": "mistral",
                "quantization": "MXFP4",
                "params": "95B",
                "revision": "9cd610c3f4de49ebdaed5ca745acee74757713d6",
                "hashesPublished": true,
                "filesCount": 10,
                "seeders": 205,
                "leechers": 19,
                "likes": 4,
                "hfLikes": 2399,
                "trendingScore": 2089.0,
                "createdAt": 1797988098
            },
            {
                "modelId": "mistralai/NemoChonk-Nano-95B-A7B-Preview",
                "title": "NemoChonk-Nano-95B-Q4_K_M.gguf",
                "type": "model",
                "infoHashHex": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "infoHashV2": null,
                "totalSize": 32212254720,
                "formats": ["gguf"],
                "license": "apache-2.0",
                "architecture": "mistral",
                "quantization": "Q4_K_M",
                "params": "95B",
                "revision": "9cd610c3f4de49ebdaed5ca745acee74757713d6",
                "hashesPublished": true,
                "filesCount": 2,
                "seeders": 12,
                "leechers": 3,
                "likes": 1,
                "hfLikes": 2399,
                "trendingScore": 2089.0,
                "createdAt": 1797989000
            },
            {
                "modelId": "Qwen/Qwen3-0.6B-FP8",
                "title": "Qwen3-0.6B-FP8",
                "type": "model",
                "infoHashHex": "8a1119f0a8d10b3985c22ad66bf74b6f2944e9e8",
                "totalSize": 1181116006,
                "formats": ["safetensors"],
                "license": "apache-2.0",
                "architecture": "qwen3",
                "quantization": "FP8",
                "params": "0.6B",
                "hashesPublished": false,
                "seeders": 2,
                "leechers": 0,
                "likes": 0,
                "hfLikes": 512,
                "trendingScore": 0.0,
                "createdAt": 1797980000
            },
            {
                "modelId": "princeton-nlp/SWE-bench_Lite",
                "title": "SWE-bench_Lite",
                "type": "dataset",
                "infoHashHex": "ca26e2533fe761d4ab487dc08378904122f0b4f4",
                "totalSize": 1258291,
                "formats": ["parquet"],
                "license": "mit",
                "hashesPublished": true,
                "seeders": 17,
                "leechers": 2,
                "likes": 2,
                "hfLikes": 880,
                "trendingScore": 15.5,
                "createdAt": 1797985000
            }
        ]
    }"#;

    #[test]
    fn parses_v060_stats_json_with_grouping_vram_likes_trending() {
        let parsed = parse_nostrface_stats(SAMPLE_V060_STATS_JSON, None).expect("parse ok");
        assert_eq!(parsed.generated_at, Some(1797990090));
        assert_eq!(parsed.total_archives, 4);
        assert_eq!(parsed.bundles.len(), 3, "NemoChonk variants must group into 1 item");
        assert_eq!(parsed.total_models, 2);
        assert_eq!(parsed.total_datasets, 1);
        assert_eq!(parsed.trending_items, 2);
        assert_eq!(parsed.vram_tagged_items, 2);

        let nemo = parsed
            .bundles
            .iter()
            .find(|b| b.item.repo_id == "mistralai/NemoChonk-Nano-95B-A7B-Preview")
            .expect("NemoChonk present");
        assert_eq!(nemo.variants.len(), 2);
        assert_eq!(nemo.item.seeders, 205);
        assert_eq!(nemo.item.likes, 4);
        assert_eq!(nemo.item.hf_likes, 2399);
        assert!((nemo.item.trending_score - 2089.0).abs() < 0.01);
        assert!((nemo.item.min_vram_gb - 33.6).abs() < 0.5, "got {}", nemo.item.min_vram_gb);
        assert!(nemo.item.badges_json.contains("sha256-manifest"));
        assert!(nemo.item.badges_json.contains("trending"));
        assert!(!nemo.item.badges_json.contains("endangered"));
        assert!(nemo.variants[0].magnet_uri.contains("urn:btih:2300356313d680587c85537f8f58f04e8ef73f67"));
        assert!(nemo.variants[0].magnet_uri.contains("urn:btmh:12205b5f197275260be2f2d8eaebf597c633714d5bcc17a4944f00de0e1416455148"));
        assert!(nemo.variants[0].magnet_uri.contains("tracker.nostrface.co"));

        let qwen = parsed
            .bundles
            .iter()
            .find(|b| b.item.repo_id == "Qwen/Qwen3-0.6B-FP8")
            .expect("Qwen present");
        assert!(qwen.item.badges_json.contains("endangered"), "2 seeders < 5 must be endangered");
        assert!(qwen.item.min_vram_gb > 0.0 && qwen.item.min_vram_gb < 2.0);

        let ds = parsed
            .bundles
            .iter()
            .find(|b| b.item.item_type == "dataset")
            .expect("dataset present");
        assert_eq!(ds.item.min_vram_gb, 0.0, "datasets must have 0.0 VRAM");
        assert_eq!(ds.item.category, "dataset");
        assert_eq!(ds.item.hf_likes, 880);
    }

    #[test]
    fn parses_rss_fallback_cleanly() {
        let xml = r#"<?xml version="1.0"?><rss><channel>
            <item>
                <title>Qwen/Qwen4-35B-A3B-Q4_K_M</title>
                <description>Fallback RSS archive magnet:?xt=urn:btih:085314b1060beaae0dd4d64e3fbbe374e13be638&amp;dn=Qwen4</description>
            </item>
        </channel></rss>"#;
        let bundles = parse_nostrface_rss(xml, 10);
        assert_eq!(bundles.len(), 1);
        assert_eq!(bundles[0].item.org, "Qwen");
        assert_eq!(bundles[0].variants[0].infohash_v1.as_deref(), Some("085314b1060beaae0dd4d64e3fbbe374e13be638"));
    }

    #[test]
    fn cache_state_detects_unchanged_snapshot() {
        let state = NostrFaceCacheState {
            etag: Some("\"abc\"".into()),
            last_modified: Some("Wed, 23 Dec 2026 01:41:38 GMT".into()),
            generated_at: Some(1797990090),
            total_archives: Some(3750),
            fetched_at: Some(1797990100),
        };
        assert!(state.is_unchanged(Some(1797990090)));
        assert!(!state.is_unchanged(Some(1797990999)));
        assert!(!state.is_unchanged(None));
    }

    #[test]
    fn db_batch_upsert_persists_v060_metadata() {
        let db = Database::open_in_memory().expect("in-memory db");
        let parsed = parse_nostrface_stats(SAMPLE_V060_STATS_JSON, None).expect("parse ok");
        let (items, merged) = db.upsert_catalog_bundles(&parsed.bundles).expect("batch upsert");
        assert_eq!(items, 3);
        assert_eq!(merged, 0);
        assert_eq!(db.count_catalog_by_adapter("nostrface").unwrap(), 3);

        let hits = db
            .search_catalog_filtered(Some("model"), Some("NemoChonk"), Some("vetted"))
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.hf_likes, 2399);
        assert_eq!(hits[0].item.likes, 4);
        assert_eq!(hits[0].item.seeders, 205);
        assert!((hits[0].item.trending_score - 2089.0).abs() < 0.01);
        assert!((hits[0].item.min_vram_gb - 33.6).abs() < 0.5);

        let view = db.inspect_item(&hits[0].item.id).expect("inspect");
        assert_eq!(view.variants.len(), 2);
    }

    #[test]
    fn relays_use_live_relay2_and_relay3_and_torznab_parses_models_and_datasets() {
        assert!(NOSTRFACE_RELAYS.contains(&"wss://relay2.nostrface.co"));
        assert!(NOSTRFACE_RELAYS.contains(&"wss://relay3.nostrface.co"));
        assert!(!NOSTRFACE_RELAYS.contains(&"wss://relay.nostrface.co"));

        let xml = r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>
          <item>
            <title>Qwen/Qwen4-35B-A3B</title>
            <link>magnet:?xt=urn:btih:085314b1060beaae0dd4d64e3fbbe374e13be638&amp;dn=Qwen</link>
            <size>113675734170</size>
            <torznab:attr name="category" value="8010"/>
            <torznab:attr name="infohash" value="085314b1060beaae0dd4d64e3fbbe374e13be638"/>
            <torznab:attr name="seeders" value="42"/>
            <torznab:attr name="peers" value="50"/>
          </item>
          <item>
            <title>cais/mmlu</title>
            <link>magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01</link>
            <size>165000000</size>
            <torznab:attr name="category" value="8020"/>
            <torznab:attr name="infohash" value="abcdef0123456789abcdef0123456789abcdef01"/>
            <torznab:attr name="seeders" value="5"/>
            <torznab:attr name="peers" value="6"/>
          </item>
        </channel></rss>"#;
        let items = parse_nostrface_torznab_xml(xml, "model");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].item.item_type, "model");
        assert_eq!(items[0].item.seeders, 42);
        assert_eq!(items[1].item.item_type, "dataset");
        assert_eq!(items[1].item.id, "dataset:cais/mmlu");
    }
}