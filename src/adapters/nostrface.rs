use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use crate::quant::estimate_vram_and_kv;
use chrono::Utc;
use serde::Deserialize;
use std::time::Duration;

pub const NOSTRFACE_RSS_URL: &str = "https://nostrface.co/feed.xml";
pub const NOSTRFACE_STATS_URL: &str = "https://nostrface.co/api/stats.json";

#[derive(Debug, Clone, Deserialize)]
pub struct NostrFaceStats {
    #[serde(default)]
    pub total_archives: Option<u64>,
    #[serde(default)]
    pub total_torrents: Option<u64>,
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
        let slug = title
            .to_ascii_lowercase()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        let is_dataset = title.to_ascii_lowercase().contains("dataset")
            || desc.to_ascii_lowercase().contains("dataset");
        let item_type = if is_dataset { "dataset" } else { "model" }.to_string();
        let quant = crate::quant::parse_quant_label(&title).map(|q| q.label);
        let (est_vram, est_kv) = estimate_vram_and_kv(4_000_000_000, quant.as_deref());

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
                "Indexed via NostrFace RSS (Model Packing Standard v1.1)".into()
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

/// Live read-only RSS metadata poll from NostrFace (zero torrent/file downloads).
pub async fn fetch_nostrface_drops(limit: usize) -> Result<Vec<CatalogBundle>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("omog/0.2.0 (read-only-indexer)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let xml = client
        .get(NOSTRFACE_RSS_URL)
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .text()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;
    Ok(parse_nostrface_rss(&xml, limit))
}
