use crate::adapters::{CatalogBundle, IndexAdapter};
use crate::db::{CatalogItem, VariantRecord};
use crate::error::Result;
use crate::quant::{estimate_kv_gb_per_8k, estimate_vram_gb, parse_quant_label};
use async_trait::async_trait;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct NostrEvent {
    pub id: String,
    pub pubkey: String,
    pub kind: u32,
    pub content: String,
    pub tags: Vec<Vec<String>>,
}

/// Schema-aligned adapter for NostrFace NIP-35 (`kind:2003`) signed catalog events.
pub struct NostrFaceAdapter {
    bundles: Vec<CatalogBundle>,
}

impl NostrFaceAdapter {
    pub fn from_events(events: &[NostrEvent]) -> Self {
        let mut bundles = Vec::new();
        for ev in events {
            if ev.kind != 2003 {
                continue;
            }
            let tag = |k: &str| -> Option<String> {
                ev.tags
                    .iter()
                    .find(|t| t.first().map(|s| s.as_str()) == Some(k))
                    .and_then(|t| t.get(1))
                    .cloned()
            };
            let repo_id = tag("d").unwrap_or_else(|| ev.id.clone());
            let (org, name) = repo_id
                .split_once('/')
                .map(|(o, n)| (o.to_string(), n.to_string()))
                .unwrap_or_else(|| ("nostrface".into(), repo_id.clone()));
            let ih1 = tag("x");
            let ih2 = tag("i");
            let files: Vec<String> = ev
                .tags
                .iter()
                .filter(|t| t.first().map(|s| s.as_str()) == Some("file"))
                .filter_map(|t| t.get(1).cloned())
                .collect();
            let size_bytes: u64 = ev
                .tags
                .iter()
                .filter(|t| t.first().map(|s| s.as_str()) == Some("file"))
                .filter_map(|t| t.get(2).and_then(|s| s.parse::<u64>().ok()))
                .sum();
            let quant_label = tag("quantization")
                .or_else(|| files.iter().find_map(|f| parse_quant_label(f)).map(|q| q.label))
                .or_else(|| parse_quant_label(&name).map(|q| q.label));
            let seeds = tag("seeders").and_then(|s| s.parse().ok()).unwrap_or(0);
            let leechers = tag("leechers").and_then(|s| s.parse().ok()).unwrap_or(0);
            let magnet = ih1
                .as_ref()
                .map(|h| format!("magnet:?xt=urn:btih:{h}&dn={name}"))
                .unwrap_or_default();
            let est_vram = estimate_vram_gb(size_bytes);
            bundles.push(CatalogBundle {
                item: CatalogItem {
                    id: repo_id.clone(),
                    asset_type: "weight".into(),
                    org,
                    name,
                    family: tag("format").unwrap_or_else(|| "gguf".into()),
                    summary: ev.content.clone(),
                    license: tag("license").unwrap_or_else(|| "unknown".into()),
                    tags_json: r#"["nostrface","nip-35"]"#.into(),
                    source_adapter: "nostrface".into(),
                    release_ts: "2026-12-19T00:00:00Z".into(),
                    min_vram_gb: est_vram,
                },
                variants: vec![VariantRecord {
                    id: format!("nf-{}", &ev.id[..ev.id.len().min(12)]),
                    item_id: repo_id,
                    infohash_v1: ih1,
                    infohash_v2: ih2,
                    quant_label,
                    files_json: serde_json::to_string(&files).unwrap_or_else(|_| "[]".into()),
                    size_bytes,
                    est_vram_gb: est_vram,
                    est_kv_gb_per_8k: estimate_kv_gb_per_8k(size_bytes),
                    magnet_uri: magnet,
                    seeds,
                    leechers,
                    has_pickle: files.iter().any(|f| f.ends_with(".pkl") || f.ends_with(".bin")),
                    terms_gated: false,
                    trust_json: serde_json::json!({"nostr_pubkey": ev.pubkey}).to_string(),
                }],
            });
        }
        Self { bundles }
    }
}

#[async_trait]
impl IndexAdapter for NostrFaceAdapter {
    fn name(&self) -> &str {
        "nostrface"
    }

    async fn search(&self, query: &str) -> Result<Vec<CatalogBundle>> {
        let q = query.to_ascii_lowercase();
        Ok(self.bundles.iter().filter(|b| b.item.id.to_ascii_lowercase().contains(&q)).cloned().collect())
    }

    async fn resolve(&self, id: &str) -> Result<Option<CatalogBundle>> {
        Ok(self.bundles.iter().find(|b| b.item.id == id).cloned())
    }
}
