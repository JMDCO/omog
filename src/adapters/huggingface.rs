use crate::adapters::{CatalogBundle, FeedAdapter};
use crate::db::CatalogItem;
use crate::error::Result;
use async_trait::async_trait;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct HfModelDrop {
    pub id: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub last_modified: String,
}

/// Schema-aligned FeedAdapter for Hugging Face `/api/models` GGUF drops.
pub struct HuggingFaceFeed {
    drops: Vec<CatalogBundle>,
}

impl HuggingFaceFeed {
    pub fn from_drops(drops: &[HfModelDrop]) -> Self {
        let bundles = drops
            .iter()
            .map(|d| {
                let (org, name) = d
                    .id
                    .split_once('/')
                    .map(|(o, n)| (o.to_string(), n.to_string()))
                    .unwrap_or_else(|| ("huggingface".into(), d.id.clone()));
                CatalogBundle {
                    item: CatalogItem {
                        id: d.id.clone(),
                        asset_type: "weight".into(),
                        org,
                        name,
                        family: "huggingface".into(),
                        summary: "Hugging Face model drop".into(),
                        license: "unknown".into(),
                        tags_json: serde_json::to_string(&d.tags).unwrap_or_else(|_| "[]".into()),
                        source_adapter: "huggingface-feed".into(),
                        release_ts: d.last_modified.clone(),
                        min_vram_gb: 0.0,
                    },
                    variants: vec![],
                }
            })
            .collect();
        Self { drops: bundles }
    }
}

#[async_trait]
impl FeedAdapter for HuggingFaceFeed {
    fn name(&self) -> &str {
        "huggingface-feed"
    }

    async fn latest_drops(&self, limit: usize) -> Result<Vec<CatalogBundle>> {
        Ok(self.drops.iter().take(limit).cloned().collect())
    }
}
