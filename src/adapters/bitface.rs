use crate::adapters::{CatalogBundle, IndexAdapter};
use crate::db::{CatalogItem, VariantRecord};
use crate::error::Result;
use crate::quant::{estimate_kv_gb_per_8k, estimate_vram_gb, parse_quant_label};
use async_trait::async_trait;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct BitFaceEntry {
    pub repo_id: String,
    pub bt_version: u8, // 1 or 2; adapter selects v1 for librqbit 9.1 compatibility
    pub infohash: String,
    pub magnet_uri: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub has_pickle: bool,
    #[serde(default)]
    pub seeds: u32,
}

/// Schema-aligned adapter for Bit Face: explicitly selects v1 entries (`btih`) over v2-only (`btmh`)
/// and preserves `has_pickle` security flags.
pub struct BitFaceAdapter {
    bundles: Vec<CatalogBundle>,
}

impl BitFaceAdapter {
    pub fn from_entries(entries: &[BitFaceEntry]) -> Self {
        let bundles = entries
            .iter()
            .filter(|e| e.bt_version == 1 && !e.magnet_uri.contains("urn:btmh:"))
            .map(|e| {
                let (org, name) = e
                    .repo_id
                    .split_once('/')
                    .map(|(o, n)| (o.to_string(), n.to_string()))
                    .unwrap_or_else(|| ("bitface".into(), e.repo_id.clone()));
                let est_vram = estimate_vram_gb(e.size_bytes);
                CatalogBundle {
                    item: CatalogItem {
                        id: e.repo_id.clone(),
                        asset_type: "weight".into(),
                        org,
                        name: name.clone(),
                        family: "bitface".into(),
                        summary: "Bit Face v1 swarm entry".into(),
                        license: "unknown".into(),
                        tags_json: r#"["bitface","bt-v1"]"#.into(),
                        source_adapter: "bitface".into(),
                        release_ts: "2026-12-19T00:00:00Z".into(),
                        min_vram_gb: est_vram,
                    },
                    variants: vec![VariantRecord {
                        id: format!("bf-{}", e.repo_id.replace('/', "-")),
                        item_id: e.repo_id.clone(),
                        infohash_v1: Some(e.infohash.clone()),
                        infohash_v2: None,
                        quant_label: parse_quant_label(&name).map(|q| q.label),
                        files_json: "[]".into(),
                        size_bytes: e.size_bytes,
                        est_vram_gb: est_vram,
                        est_kv_gb_per_8k: estimate_kv_gb_per_8k(e.size_bytes),
                        magnet_uri: e.magnet_uri.clone(),
                        seeds: e.seeds,
                        leechers: 0,
                        has_pickle: e.has_pickle,
                        terms_gated: false,
                        trust_json: serde_json::json!({"has_pickle": e.has_pickle}).to_string(),
                    }],
                }
            })
            .collect();
        Self { bundles }
    }
}

#[async_trait]
impl IndexAdapter for BitFaceAdapter {
    fn name(&self) -> &str {
        "bitface"
    }

    async fn search(&self, query: &str) -> Result<Vec<CatalogBundle>> {
        let q = query.to_ascii_lowercase();
        Ok(self.bundles.iter().filter(|b| b.item.id.to_ascii_lowercase().contains(&q)).cloned().collect())
    }

    async fn resolve(&self, id: &str) -> Result<Option<CatalogBundle>> {
        Ok(self.bundles.iter().find(|b| b.item.id == id).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn selects_v1_and_preserves_has_pickle() {
        let entries = vec![
            BitFaceEntry {
                repo_id: "org/model-v1".into(),
                bt_version: 1,
                infohash: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                magnet_uri: "magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                size_bytes: 5_000_000_000,
                has_pickle: true,
                seeds: 7,
            },
            BitFaceEntry {
                repo_id: "org/model-v2-only".into(),
                bt_version: 2,
                infohash: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                magnet_uri: "magnet:?xt=urn:btmh:1220bbbb".into(),
                size_bytes: 5_000_000_000,
                has_pickle: false,
                seeds: 7,
            },
        ];
        let adapter = BitFaceAdapter::from_entries(&entries);
        let hits = adapter.search("org/").await.unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].variants[0].has_pickle);
    }
}
