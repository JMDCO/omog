pub mod bitface;
pub mod github_releases;
pub mod github_tools;
pub mod huggingface;
pub mod hub_common;
pub mod modelscope;
pub mod modeltorrent;
pub mod nostrface;
pub mod openface;
pub mod pirateface;
pub mod starter_catalog;
pub mod swarmfinder;

use crate::db::{CatalogItem, Database, VariantRecord};
use crate::error::Result;
use serde::{Deserialize, Serialize};

#[async_trait::async_trait]
pub trait IndexAdapter: Send + Sync {
    fn name(&self) -> &str;
    async fn search(&self, query: &str) -> Result<Vec<CatalogBundle>>;
    async fn resolve(&self, id: &str) -> Result<Option<CatalogBundle>>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogBundle {
    pub item: CatalogItem,
    pub variants: Vec<VariantRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSummary {
    pub adapter: String,
    pub fetched_items: usize,
    pub merged_swarms: usize,
    pub notes: Vec<String>,
}

/// Seeds the offline catalog with:
/// - All 14 curated AI tools from Mimir's embedded `omog-tools-starter-catalog.json` (13 active + Heretic archived ref)
/// - Representative open-weight models (endangered <5 seeds, verified org, terms-gated, pickle-warning)
/// - First-class Dataset entry (`RyokoAI/ShareGPT52K`)
pub fn seed_offline_catalog(db: &Database) -> Result<usize> {
    let mut count = 0usize;

    // 1. All 14 curated AI tools from embedded starter catalog
    for bundle in starter_catalog::load_starter_tool_bundles() {
        db.upsert_catalog_item(&bundle.item)?;
        for v in &bundle.variants {
            let _ = db.upsert_variant(v)?;
        }
        count += 1;
    }

    // 2. Curated sample models + dataset (zero downloads; offline metadata)
    let sample_bundles = vec![
        CatalogBundle {
            item: CatalogItem {
                id: "model:unsloth/Qwen3-32B-GGUF".into(),
                item_type: "model".into(),
                slug: "qwen3-32b-gguf".into(),
                org: "unsloth".into(),
                name: "Qwen3-32B-GGUF".into(),
                category: "llm".into(),
                repo_id: "unsloth/Qwen3-32B-GGUF".into(),
                version: "main".into(),
                revision: "a91f402".into(),
                family: "Qwen3".into(),
                summary: "Unsloth Dynamic GGUF quantizations of Qwen3-32B (MPS v1.1 merged swarm across hubs)".into(),
                license: "Apache-2.0".into(),
                platforms_json: r#"["linux-x86_64","vulkan","rocm","macos-arm64"]"#.into(),
                formats_json: r#"["gguf"]"#.into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "verified_org".into(),
                badges_json: r#"["sha256-verified","upstream-signed","safetensors-only","mps-v1.1","swarm-seeded"]"#.into(),
                tags_json: r#"["gguf","llm","qwen3","mps-v1.1"]"#.into(),
                source_adapter: "nostrface".into(),
                release_ts: "2026-12-19T18:00:00Z".into(),
                min_vram_gb: 22.4,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            },
            variants: vec![
                VariantRecord {
                    id: "qwen3-32b-q4km".into(),
                    item_id: "model:unsloth/Qwen3-32B-GGUF".into(),
                    infohash_v1: Some("1111111111111111111111111111111111111111".into()),
                    infohash_v2: Some("2222222222222222222222222222222222222222222222222222222222222222".into()),
                    quant_label: Some("Q4_K_M".into()),
                    files_json: r#"["Qwen3-32B-Q4_K_M.gguf"]"#.into(),
                    size_bytes: 19_800_000_000,
                    est_vram_gb: 22.4,
                    est_kv_gb_per_8k: 1.8,
                    magnet_uri: "magnet:?xt=urn:btih:1111111111111111111111111111111111111111&dn=Qwen3-32B-Q4_K_M".into(),
                    magnet_v2_only: false,
                    seeds: 23,
                    leechers: 6,
                    has_pickle: false,
                    terms_gated: false,
                    terms_accepted_at: None,
                    trust_source: "verified_org".into(),
                    packing_version: Some("mps-1.1".into()),
                    webseeds_json: "[]".into(),
                    badges_json: r#"["sha256-verified","upstream-signed","mps-v1.1","swarm-seeded"]"#.into(),
                    trust_json: r#"{"verified_org":true,"sha256_manifest":true}"#.into(),
                },
                VariantRecord {
                    id: "qwen3-32b-q80".into(),
                    item_id: "model:unsloth/Qwen3-32B-GGUF".into(),
                    infohash_v1: Some("3333333333333333333333333333333333333333".into()),
                    infohash_v2: None,
                    quant_label: Some("Q8_0".into()),
                    files_json: r#"["Qwen3-32B-Q8_0.gguf"]"#.into(),
                    size_bytes: 34_800_000_000,
                    est_vram_gb: 39.0,
                    est_kv_gb_per_8k: 2.1,
                    magnet_uri: "magnet:?xt=urn:btih:3333333333333333333333333333333333333333&dn=Qwen3-32B-Q8_0".into(),
                    magnet_v2_only: false,
                    seeds: 3,
                    leechers: 2,
                    has_pickle: false,
                    terms_gated: false,
                    terms_accepted_at: None,
                    trust_source: "indexer_key".into(),
                    packing_version: Some("mps-1.1".into()),
                    webseeds_json: "[]".into(),
                    badges_json: r#"["sha256-verified","mps-v1.1"]"#.into(),
                    trust_json: r#"{"signed_by":"indexer_key","endangered":true}"#.into(),
                },
            ],
        },
        CatalogBundle {
            item: CatalogItem {
                id: "dataset:RyokoAI/ShareGPT52K".into(),
                item_type: "dataset".into(),
                slug: "sharegpt52k".into(),
                org: "RyokoAI".into(),
                name: "ShareGPT52K".into(),
                category: "dataset".into(),
                repo_id: "RyokoAI/ShareGPT52K".into(),
                version: "main".into(),
                revision: "f81c20b".into(),
                family: "instruct-dataset".into(),
                summary: "Open multi-turn conversation dataset indexed on NostrFace (endangered swarm <5 seeds)".into(),
                license: "Apache-2.0".into(),
                platforms_json: r#"["linux-x86_64","python"]"#.into(),
                formats_json: r#"["parquet","jsonl"]"#.into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "indexer_key".into(),
                badges_json: r#"["sha256-verified","safetensors-only","mps-v1.1"]"#.into(),
                tags_json: r#"["dataset","sharegpt","endangered"]"#.into(),
                source_adapter: "nostrface".into(),
                release_ts: "2026-12-19T14:00:00Z".into(),
                min_vram_gb: 0.0,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            },
            variants: vec![VariantRecord {
                id: "sharegpt52k-main".into(),
                item_id: "dataset:RyokoAI/ShareGPT52K".into(),
                infohash_v1: Some("5555555555555555555555555555555555555555".into()),
                infohash_v2: None,
                quant_label: Some("parquet".into()),
                files_json: r#"["sg_90k_part1.json","sg_90k_part2.json"]"#.into(),
                size_bytes: 678_000_000,
                est_vram_gb: 0.0,
                est_kv_gb_per_8k: 0.0,
                magnet_uri: "magnet:?xt=urn:btih:5555555555555555555555555555555555555555&dn=ShareGPT52K".into(),
                magnet_v2_only: false,
                seeds: 2,
                leechers: 1,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source: "indexer_key".into(),
                packing_version: Some("mps-1.1".into()),
                webseeds_json: "[]".into(),
                badges_json: r#"["sha256-verified","mps-v1.1"]"#.into(),
                trust_json: r#"{"signed_by":"indexer_key","endangered":true}"#.into(),
            }],
        },
        CatalogBundle {
            item: CatalogItem {
                id: "model:meta-llama/llama-4-scout-17b-16e".into(),
                item_type: "model".into(),
                slug: "llama-4-scout-17b-16e".into(),
                org: "meta-llama".into(),
                name: "Llama-4-Scout-17B-16E".into(),
                category: "llm".into(),
                repo_id: "meta-llama/llama-4-scout-17b-16e".into(),
                version: "main".into(),
                revision: "c33d09a".into(),
                family: "Llama-4".into(),
                summary: "Terms-gated MoE weights (never auto-approved; requires explicit human review)".into(),
                license: "Llama-4-Community".into(),
                platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
                formats_json: r#"["gguf"]"#.into(),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: "verified_org".into(),
                badges_json: r#"["upstream-signed","swarm-seeded"]"#.into(),
                tags_json: r#"["moe","terms-gated"]"#.into(),
                source_adapter: "openface".into(),
                release_ts: "2026-12-18T12:00:00Z".into(),
                min_vram_gb: 68.0,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            },
            variants: vec![VariantRecord {
                id: "llama4-scout-q4km".into(),
                item_id: "model:meta-llama/llama-4-scout-17b-16e".into(),
                infohash_v1: Some("a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3".into()),
                infohash_v2: None,
                quant_label: Some("Q4_K_M".into()),
                files_json: r#"["Llama-4-Scout-Q4_K_M.gguf"]"#.into(),
                size_bytes: 64_000_000_000,
                est_vram_gb: 71.7,
                est_kv_gb_per_8k: 3.6,
                magnet_uri: "magnet:?xt=urn:btih:a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3&dn=Llama-4-Scout-Q4_K_M".into(),
                magnet_v2_only: false,
                seeds: 19,
                leechers: 5,
                has_pickle: false,
                terms_gated: true,
                terms_accepted_at: None,
                trust_source: "verified_org".into(),
                packing_version: Some("mps-1.1".into()),
                webseeds_json: "[]".into(),
                badges_json: r#"["upstream-signed","mps-v1.1","swarm-seeded"]"#.into(),
                trust_json: r#"{"verified_org":true,"terms_gated":true}"#.into(),
            }],
        },
    ];

    for bundle in sample_bundles {
        db.upsert_catalog_item(&bundle.item)?;
        for v in &bundle.variants {
            let _ = db.upsert_variant(v)?;
        }
        count += 1;
    }

    // 3. Mimir's 15 starter datasets (omog_datasets_starter_v2), upserted by id so the
    //    earlier sample ShareGPT52K entry is replaced by the verified record.
    for bundle in starter_catalog::load_starter_dataset_bundles() {
        db.upsert_catalog_item(&bundle.item)?;
        for v in &bundle.variants {
            let _ = db.upsert_variant(v)?;
        }
        count += 1;
    }

    Ok(count)
}

/// Runs live read-only HTTP/JSON/RSS metadata polling for the requested adapter (or all enabled adapters)
/// and merges results into SQLite deduplicating by `infohash_v1` / `infohash_v2`.
/// Pirate Face metadata comes from its documented API host. NEVER downloads payload files!
pub async fn sync_live_adapters(db: &Database, adapter: Option<&str>) -> Result<Vec<SyncSummary>> {
    let target = adapter.unwrap_or("all").to_ascii_lowercase();
    let mut summaries = Vec::new();

    if target == "all" || target == "nostrface" {
        summaries.push(nostrface::sync_nostrface(db).await);
    }

    if target == "all" || target == "openface" {
        match openface::fetch_openface_catalog().await {
            Ok(bundles) => {
                let models = bundles.iter().filter(|b| b.item.item_type == "model").count();
                let datasets = bundles.iter().filter(|b| b.item.item_type == "dataset").count();
                let (fetched, merged) = db.upsert_catalog_bundles(&bundles)?;
                summaries.push(SyncSummary {
                    adapter: "openface".into(),
                    fetched_items: fetched,
                    merged_swarms: merged,
                    notes: vec![format!(
                        "Polled https://openface.co/api/v1/repos?slim=1 ({models} models, {datasets} datasets)"
                    )],
                });
            }
            Err(e) => summaries.push(SyncSummary {
                adapter: "openface".into(),
                fetched_items: 0,
                merged_swarms: 0,
                notes: vec![format!("Poll error: {e}")],
            }),
        }
    }

    if target == "all" || target == "bitface" {
        match bitface::fetch_bitface_models().await {
            Ok(bundles) => {
                let mut merged = 0usize;
                for b in &bundles {
                    db.upsert_catalog_item(&b.item)?;
                    for v in &b.variants {
                        if db.upsert_variant(v)? {
                            merged += 1;
                        }
                    }
                }
                summaries.push(SyncSummary {
                    adapter: "bitface".into(),
                    fetched_items: bundles.len(),
                    merged_swarms: merged,
                    notes: vec!["Polled https://api.bitface.co/api/v1/models (v1 preferred, v2-only flagged)".into()],
                });
            }
            Err(e) => summaries.push(SyncSummary {
                adapter: "bitface".into(),
                fetched_items: 0,
                merged_swarms: 0,
                notes: vec![format!("Poll error: {e}")],
            }),
        }
    }

    if target == "all" || target == "huggingface" {
        match huggingface::fetch_hf_trending_gguf().await {
            Ok(bundles) => {
                for b in &bundles {
                    db.upsert_catalog_item(&b.item)?;
                    for v in &b.variants {
                        let _ = db.upsert_variant(v)?;
                    }
                }
                summaries.push(SyncSummary {
                    adapter: "huggingface".into(),
                    fetched_items: bundles.len(),
                    merged_swarms: 0,
                    notes: vec!["Polled Hugging Face trending GGUF discovery API (read-only)".into()],
                });
            }
            Err(e) => summaries.push(SyncSummary {
                adapter: "huggingface".into(),
                fetched_items: 0,
                merged_swarms: 0,
                notes: vec![format!("Poll error: {e}")],
            }),
        }
    }

    if target == "all" || target == "swarmfinder" || target == "swarm" {
        match swarmfinder::fetch_swarmfinder_catalog().await {
            Ok(bundles) => {
                let (fetched, merged) = db.upsert_catalog_bundles(&bundles)?;
                summaries.push(SyncSummary {
                    adapter: "swarmfinder".into(),
                    fetched_items: fetched,
                    merged_swarms: merged,
                    notes: vec!["Polled https://swarm.qcai.uk/api/catalog (cross-hub aggregator)".into()],
                });
            }
            Err(e) => summaries.push(SyncSummary {
                adapter: "swarmfinder".into(),
                fetched_items: 0,
                merged_swarms: 0,
                notes: vec![format!("Poll error: {e}")],
            }),
        }
    }

    for hub in ["pirateface", "modelscope"] {
        if target == "all" || target == hub {
            let fetched = if hub == "pirateface" {
                tokio::time::timeout(std::time::Duration::from_secs(12), pirateface::fetch_featured()).await
            } else {
                tokio::time::timeout(std::time::Duration::from_secs(12), modelscope::fetch_featured()).await
            };
            let (count, merged, notes) = match fetched {
                Ok(Ok(items)) => {
                    let (count, merged) = db.merge_additional_hub_bundles(&items)?;
                    (count, merged, vec![format!("Polled {hub} public catalog (read-only)")])
                }
                Ok(Err(e)) => (0, 0, vec![format!("Poll error: {e}")]),
                Err(_) => (0, 0, vec!["Poll error: timed out".into()]),
            };
            summaries.push(SyncSummary {
                adapter: hub.into(),
                fetched_items: count,
                merged_swarms: merged,
                notes,
            });
        }
    }

    if target == "github_releases" || target == "tools" {
        let mut checked = 0usize;
        let mut notes = Vec::new();
        for rule in github_releases::default_tool_rules().into_iter().take(3) {
            match github_releases::check_github_release(&rule, None).await {
                Ok(Some(upd)) => {
                    checked += 1;
                    notes.push(format!("{} -> {}", upd.slug, upd.latest_tag));
                }
                Ok(None) => notes.push(format!("{}: no matching release", rule.slug)),
                Err(e) => notes.push(format!("{}: {e}", rule.slug)),
            }
        }
        summaries.push(SyncSummary {
            adapter: "github_releases".into(),
            fetched_items: checked,
            merged_swarms: 0,
            notes,
        });
    }

    if target == "all" || target == "tools" || target == "github_tools" || target == "github_releases" {
        let client = github_tools::HttpRepoSearchClient::new();
        let report = github_tools::discover_github_tools(db, &client, false).await;
        summaries.push(report.to_summary());
    }

    if target == "aur" || target == "aur_rpc" {
        match github_releases::check_aur_packages(&["llama.cpp-gfx1151", "python-hermes-agent"]).await {
            Ok(pkgs) => summaries.push(SyncSummary {
                adapter: "aur_rpc".into(),
                fetched_items: pkgs.len(),
                merged_swarms: 0,
                notes: pkgs
                    .into_iter()
                    .map(|p| format!("{} {} (out_of_date={})", p.name, p.version, p.out_of_date.is_some()))
                    .collect(),
            }),
            Err(e) => summaries.push(SyncSummary {
                adapter: "aur_rpc".into(),
                fetched_items: 0,
                merged_swarms: 0,
                notes: vec![format!("Poll error: {e}")],
            }),
        }
    }

    Ok(summaries)
}

/// Runs parallel read-only live search queries across OpenFace (models+datasets),
/// Bit Face (models), NostrFace Torznab (models+datasets), Swarm Finder,
/// Pirate Face (torrents), and ModelScope (HTTP models+datasets),
/// upserting returned matches into SQLite so /v1/drops serves unified results.
pub async fn live_search_adapters(
    db: &Database,
    query: &str,
    item_type: Option<&str>,
) -> usize {
    let q = query.trim();
    if q.is_empty() {
        return 0;
    }
    let kind = item_type.map(|s| s.to_ascii_lowercase());
    let include_models = !matches!(kind.as_deref(), Some("dataset") | Some("datasets") | Some("tool") | Some("tools"));
    let include_tools_only = matches!(kind.as_deref(), Some("tool") | Some("tools"));
    if include_tools_only {
        return 0;
    }

    const HUB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);
    let (of_res, bf_res, nf_res, sf_res, pf_res, ms_res) = tokio::join!(
        tokio::time::timeout(HUB_TIMEOUT, openface::search_openface_repos(q, item_type, 25)),
        tokio::time::timeout(HUB_TIMEOUT, async {
            if include_models {
                bitface::search_bitface_models(q, 25).await
            } else {
                Ok(Vec::new())
            }
        }),
        tokio::time::timeout(HUB_TIMEOUT, nostrface::search_nostrface_torznab(q, item_type, 25)),
        tokio::time::timeout(HUB_TIMEOUT, swarmfinder::search_swarmfinder(q, 25)),
        tokio::time::timeout(HUB_TIMEOUT, pirateface::search_pirateface(q, item_type, 25)),
        tokio::time::timeout(
            std::time::Duration::from_secs(6),
            modelscope::search_modelscope(q, item_type, 15)
        ),
    );

    let mut bundles = Vec::new();
    for res in [of_res, bf_res, nf_res, sf_res] {
        if let Ok(Ok(items)) = res {
            bundles.extend(items);
        }
    }
    let mut additional = Vec::new();
    for res in [pf_res, ms_res] {
        if let Ok(Ok(items)) = res {
            additional.extend(items);
        }
    }
    store_live_results(db, &bundles, &additional)
}

fn store_live_results(db: &Database, bundles: &[CatalogBundle], additional: &[CatalogBundle]) -> usize {
    let existing = if bundles.is_empty() {
        0
    } else {
        db.upsert_catalog_bundles(bundles).map(|(n, _)| n).unwrap_or(0)
    };
    let added = if additional.is_empty() {
        0
    } else {
        db.merge_additional_hub_bundles(additional).map(|(n, _)| n).unwrap_or(0)
    };
    existing + added
}

#[cfg(test)]
mod new_hubs_tests;
