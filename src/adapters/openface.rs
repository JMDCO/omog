use crate::adapters::{CatalogBundle, IndexAdapter};
use crate::db::{CatalogItem, VariantRecord};
use crate::error::Result;
use crate::quant::{estimate_kv_gb_per_8k, estimate_vram_gb, parse_quant_label};
use async_trait::async_trait;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct OpenFaceRow {
    repo_id: String,
    #[serde(default)]
    infohash_v1: Option<String>,
    #[serde(default)]
    infohash_v2: Option<String>,
    #[serde(default)]
    magnet: String,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    verified_org: bool,
    #[serde(default)]
    security_status: String,
    #[serde(default)]
    seeds: u32,
}

/// Schema-aligned adapter for OpenFace `catalog.jsonl` snapshots.
pub struct OpenFaceAdapter {
    bundles: Vec<CatalogBundle>,
}

impl OpenFaceAdapter {
    pub fn from_jsonl(jsonl: &str) -> Result<Self> {
        let mut bundles = Vec::new();
        for line in jsonl.lines().filter(|l| !l.trim().is_empty()) {
            let row: OpenFaceRow = serde_json::from_str(line)?;
            let (org, name) = row
                .repo_id
                .split_once('/')
                .map(|(o, n)| (o.to_string(), n.to_string()))
                .unwrap_or_else(|| ("openface".into(), row.repo_id.clone()));
            let magnet = if !row.magnet.is_empty() {
                row.magnet
            } else if let Some(ref ih1) = row.infohash_v1 {
                format!("magnet:?xt=urn:btih:{ih1}&dn={name}")
            } else {
                String::new()
            };
            let est_vram = estimate_vram_gb(row.size_bytes);
            bundles.push(CatalogBundle {
                item: CatalogItem {
                    id: row.repo_id.clone(),
                    asset_type: "weight".into(),
                    org,
                    name: name.clone(),
                    family: "openface".into(),
                    summary: format!("OpenFace catalog entry ({})", row.security_status),
                    license: "unknown".into(),
                    tags_json: r#"["openface","mps-v1.1"]"#.into(),
                    source_adapter: "openface".into(),
                    release_ts: "2026-12-19T00:00:00Z".into(),
                    min_vram_gb: est_vram,
                },
                variants: vec![VariantRecord {
                    id: format!("of-{}", row.repo_id.replace('/', "-")),
                    item_id: row.repo_id,
                    infohash_v1: row.infohash_v1,
                    infohash_v2: row.infohash_v2,
                    quant_label: parse_quant_label(&name).map(|q| q.label),
                    files_json: "[]".into(),
                    size_bytes: row.size_bytes,
                    est_vram_gb: est_vram,
                    est_kv_gb_per_8k: estimate_kv_gb_per_8k(row.size_bytes),
                    magnet_uri: magnet,
                    seeds: row.seeds,
                    leechers: 0,
                    has_pickle: false,
                    terms_gated: false,
                    trust_json: serde_json::json!({"verified_org": row.verified_org, "security": row.security_status}).to_string(),
                }],
            });
        }
        Ok(Self { bundles })
    }
}

#[async_trait]
impl IndexAdapter for OpenFaceAdapter {
    fn name(&self) -> &str {
        "openface"
    }

    async fn search(&self, query: &str) -> Result<Vec<CatalogBundle>> {
        let q = query.to_ascii_lowercase();
        Ok(self.bundles.iter().filter(|b| b.item.id.to_ascii_lowercase().contains(&q)).cloned().collect())
    }

    async fn resolve(&self, id: &str) -> Result<Option<CatalogBundle>> {
        Ok(self.bundles.iter().find(|b| b.item.id == id).cloned())
    }
}
