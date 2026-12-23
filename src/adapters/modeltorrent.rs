use crate::adapters::{CatalogBundle, IndexAdapter};
use crate::db::{CatalogItem, VariantRecord};
use crate::error::Result;
use crate::quant::{estimate_kv_gb_per_8k, estimate_vram_gb, parse_quant_label};
use async_trait::async_trait;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct MtCatalog {
    models: Vec<MtModel>,
}

#[derive(Debug, Deserialize)]
struct MtModel {
    id: String,
    org: String,
    name: String,
    #[serde(default)]
    family: String,
    #[serde(default)]
    summary: String,
    #[serde(default = "default_license")]
    license: String,
    #[serde(default)]
    asset_type: Option<String>,
    magnet_uri: String,
    infohash_v1: Option<String>,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    seeds: u32,
    #[serde(default)]
    leechers: u32,
    #[serde(default)]
    terms_gated: bool,
    #[serde(default)]
    has_pickle: bool,
}

fn default_license() -> String {
    "unknown".into()
}

pub struct ModelTorrentJsonAdapter {
    bundles: Vec<CatalogBundle>,
}

impl ModelTorrentJsonAdapter {
    pub fn from_json_str(raw: &str) -> Result<Self> {
        let parsed: MtCatalog = serde_json::from_str(raw)?;
        let bundles = parsed
            .models
            .into_iter()
            .map(|m| {
                let quant = m
                    .files
                    .iter()
                    .find_map(|f| parse_quant_label(f))
                    .or_else(|| parse_quant_label(&m.name))
                    .map(|q| q.label);
                let est_vram_gb = estimate_vram_gb(m.size_bytes);
                let est_kv = estimate_kv_gb_per_8k(m.size_bytes);
                let item_type = match m.asset_type.as_deref() {
                    Some("tool") => "tool",
                    Some("dataset") => "dataset",
                    _ => "model",
                }
                .to_string();
                let var_id = format!("mt-{}", m.id.replace('/', "-"));
                CatalogBundle {
                    item: CatalogItem {
                        id: m.id.clone(),
                        item_type,
                        slug: m.id.to_ascii_lowercase().replace('/', "-"),
                        org: m.org.clone(),
                        name: m.name.clone(),
                        category: "llm".into(),
                        repo_id: m.id.clone(),
                        version: "main".into(),
                        revision: "main".into(),
                        family: m.family,
                        summary: m.summary,
                        license: m.license,
                        platforms_json: r#"["linux-x86_64"]"#.into(),
                        formats_json: r#"["gguf"]"#.into(),
                        packages_json: "[]".into(),
                        upstream_status: "active".into(),
                        trust_source: "unverified".into(),
                        badges_json: "[]".into(),
                        tags_json: r#"["modeltorrent"]"#.into(),
                        source_adapter: "modeltorrent-json".into(),
                        release_ts: "2026-12-19T00:00:00Z".into(),
                        min_vram_gb: est_vram_gb,
                        vetting_status: "vetted".into(),
                        likes: 0,
                        hf_likes: 0,
                        trending_score: 0.0,
                        seeders: 0,
                    },
                    variants: vec![VariantRecord {
                        id: var_id,
                        item_id: m.id,
                        infohash_v1: m.infohash_v1,
                        infohash_v2: None,
                        quant_label: quant,
                        files_json: serde_json::to_string(&m.files).unwrap_or_else(|_| "[]".into()),
                        size_bytes: m.size_bytes,
                        est_vram_gb,
                        est_kv_gb_per_8k: est_kv,
                        magnet_uri: m.magnet_uri,
                        magnet_v2_only: false,
                        seeds: m.seeds,
                        leechers: m.leechers,
                        has_pickle: m.has_pickle,
                        terms_gated: m.terms_gated,
                        terms_accepted_at: None,
                        trust_source: "unverified".into(),
                        packing_version: None,
                        webseeds_json: "[]".into(),
                        badges_json: "[]".into(),
                        trust_json: r#"{"source":"modeltorrent-json"}"#.into(),
                    }],
                }
            })
            .collect();
        Ok(Self { bundles })
    }
}

#[async_trait]
impl IndexAdapter for ModelTorrentJsonAdapter {
    fn name(&self) -> &str {
        "modeltorrent-json"
    }

    async fn search(&self, query: &str) -> Result<Vec<CatalogBundle>> {
        let q = query.to_ascii_lowercase();
        Ok(self
            .bundles
            .iter()
            .filter(|b| {
                b.item.id.to_ascii_lowercase().contains(&q)
                    || b.item.name.to_ascii_lowercase().contains(&q)
                    || b.item.org.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect())
    }

    async fn resolve(&self, id: &str) -> Result<Option<CatalogBundle>> {
        Ok(self.bundles.iter().find(|b| b.item.id == id).cloned())
    }
}
