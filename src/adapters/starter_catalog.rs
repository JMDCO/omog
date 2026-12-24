use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use serde::{Deserialize, Serialize};

pub const STARTER_CATALOG_JSON: &str = include_str!("../../data/tools-starter.json");

#[derive(Debug, Clone, Deserialize)]
struct StarterRoot {
    tools: Vec<StarterTool>,
}

#[derive(Debug, Clone, Deserialize)]
struct StarterTool {
    slug: String,
    name: String,
    category: String,
    summary: String,
    repo: String,
    repo_url: String,
    license: String,
    #[serde(default)]
    upstream_status: Option<String>,
    #[serde(default)]
    platforms: Vec<String>,
    #[serde(default)]
    aur_packages: Vec<StarterAurPkg>,
    latest_release: Option<StarterRelease>,
    release_assets: Option<StarterAssets>,
}

#[derive(Debug, Clone, Deserialize)]
struct StarterAurPkg {
    name: String,
    version: String,
    repo: String,
}

#[derive(Debug, Clone, Deserialize)]
struct StarterRelease {
    tag: Option<String>,
    published_at_utc: Option<String>,
    latest_build: Option<StarterBuild>,
}

#[derive(Debug, Clone, Deserialize)]
struct StarterBuild {
    tag: Option<String>,
    published_at_utc: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct StarterAssets {
    #[serde(default)]
    selected: Vec<StarterSelectedAsset>,
    #[serde(default)]
    attestations: Option<serde_json::Value>,
    #[serde(default)]
    signatures: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct StarterSelectedAsset {
    name: String,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolPackageInfo {
    pub manager: String, // "arch-extra" | "aur"
    pub name: String,
    pub version: String,
    pub out_of_date: bool,
}

#[derive(Debug, Clone)]
pub struct ToolReleaseRule {
    pub slug: String,
    pub repo: String,
    pub include_prereleases: bool,
    pub prerelease_only: bool,
    pub ignore_tag_prefixes: Vec<&'static str>,
}

pub fn per_tool_release_rules() -> Vec<ToolReleaseRule> {
    vec![
        ToolReleaseRule {
            slug: "llama-cpp".into(),
            repo: "ggml-org/llama.cpp".into(),
            include_prereleases: true,
            prerelease_only: false,
            ignore_tag_prefixes: vec![],
        },
        ToolReleaseRule {
            slug: "oathburn".into(),
            repo: "Oathbreaker-AI/oathburn".into(),
            include_prereleases: true,
            prerelease_only: true,
            ignore_tag_prefixes: vec![],
        },
        ToolReleaseRule {
            slug: "hermes-agent".into(),
            repo: "NousResearch/hermes-agent".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec!["canary."],
        },
        ToolReleaseRule {
            slug: "opencode".into(),
            repo: "anomalyco/opencode".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec!["canary.", "desktop-"],
        },
        ToolReleaseRule {
            slug: "goose".into(),
            repo: "aaif-goose/goose".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec!["vscode-", "cli-"],
        },
        ToolReleaseRule {
            slug: "unsloth".into(),
            repo: "unslothai/unsloth".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec![],
        },
        ToolReleaseRule {
            slug: "ollama".into(),
            repo: "ollama/ollama".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec![],
        },
        ToolReleaseRule {
            slug: "llamafactory".into(),
            repo: "hiyouga/LlamaFactory".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec![],
        },
        ToolReleaseRule {
            slug: "freetoken".into(),
            repo: "FlashML-org/FreeToken".into(),
            include_prereleases: false,
            prerelease_only: false,
            ignore_tag_prefixes: vec![],
        },
    ]
}

fn normalize_platforms(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in raw {
        let lower = p.to_ascii_lowercase();
        if lower.contains("vulkan") {
            out.push("vulkan".into());
        } else if lower.contains("rocm") {
            out.push("rocm".into());
        } else if lower.contains("linux-x86_64") || lower.contains("linux") {
            out.push("linux-x86_64".into());
        } else if lower.contains("macos-arm64") || lower.contains("mlx") {
            out.push("macos-arm64".into());
        } else if lower.contains("python") {
            out.push("python".into());
        } else if lower.contains("source") {
            out.push("source".into());
        } else if lower.contains("cuda") {
            out.push("cuda".into());
        } else {
            out.push(p.clone());
        }
    }
    out.sort();
    out.dedup();
    out
}

fn infer_formats(assets: Option<&StarterAssets>) -> Vec<String> {
    let mut fmts = Vec::new();
    if let Some(a) = assets {
        for sel in &a.selected {
            let n = sel.name.to_ascii_lowercase();
            if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
                fmts.push("tar.gz".into());
            } else if n.ends_with(".deb") {
                fmts.push("deb".into());
            } else if n.ends_with(".appimage") {
                fmts.push("AppImage".into());
            } else if n.ends_with(".whl") {
                fmts.push("wheel".into());
            }
        }
    }
    if fmts.is_empty() {
        fmts.push("tar.gz".into());
    }
    fmts.sort();
    fmts.dedup();
    fmts
}

pub fn load_starter_tool_bundles() -> Vec<CatalogBundle> {
    let parsed: StarterRoot = match serde_json::from_str(STARTER_CATALOG_JSON) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    parsed
        .tools
        .into_iter()
        .map(|t| {
            let org = t.repo.split('/').next().unwrap_or("community").to_string();
            let is_archived = t
                .upstream_status
                .as_deref()
                .map(|s| s.eq_ignore_ascii_case("archived"))
                .unwrap_or(false);
            let upstream_status = if is_archived { "archived" } else { "active" }.to_string();

            let (version, release_ts) = if let Some(ref rel) = t.latest_release {
                if let Some(ref b) = rel.latest_build {
                    (
                        b.tag.clone().or_else(|| rel.tag.clone()).unwrap_or_else(|| "latest".into()),
                        b.published_at_utc
                            .clone()
                            .or_else(|| rel.published_at_utc.clone())
                            .unwrap_or_else(|| "2026-12-20T00:00:00Z".into()),
                    )
                } else {
                    (
                        rel.tag.clone().unwrap_or_else(|| "latest".into()),
                        rel.published_at_utc
                            .clone()
                            .unwrap_or_else(|| "2026-12-20T00:00:00Z".into()),
                    )
                }
            } else {
                ("latest".into(), "2026-12-20T00:00:00Z".into())
            };

            let packages: Vec<ToolPackageInfo> = t
                .aur_packages
                .iter()
                .map(|p| {
                    let rl = p.repo.to_ascii_lowercase();
                    let manager = if rl.contains("extra") || rl.contains("official") {
                        "arch-extra"
                    } else {
                        "aur"
                    }
                    .to_string();
                    let out_of_date = rl.contains("out-of-date");
                    ToolPackageInfo {
                        manager,
                        name: p.name.clone(),
                        version: p.version.clone(),
                        out_of_date,
                    }
                })
                .collect();

            let platforms = normalize_platforms(&t.platforms);
            let formats = infer_formats(t.release_assets.as_ref());

            let has_attestation = t
                .release_assets
                .as_ref()
                .and_then(|a| a.attestations.as_ref())
                .map(|v| {
                    let s = v.to_string().to_ascii_lowercase();
                    s.contains("present") || s.contains("github") || s.contains("sigstore")
                })
                .unwrap_or(false);
            let has_sig = t
                .release_assets
                .as_ref()
                .and_then(|a| a.signatures.as_ref())
                .map(|v| {
                    let s = v.to_string().to_ascii_lowercase();
                    !s.contains("none") && !s.is_empty() && s != "null"
                })
                .unwrap_or(false);

            let trust_source = if has_attestation {
                "github_attestation"
            } else if has_sig {
                "sigstore"
            } else {
                "verified_org"
            }
            .to_string();

            let mut badges = vec!["upstream-release-only".to_string()];
            if has_attestation || has_sig {
                badges.push("upstream-signed".into());
            }
            if is_archived {
                badges.push("archived-upstream".into());
            }

            let total_size: u64 = t
                .release_assets
                .as_ref()
                .map(|a| a.selected.iter().filter_map(|s| s.size_bytes).sum())
                .unwrap_or(0);
            let file_names: Vec<String> = t
                .release_assets
                .as_ref()
                .map(|a| a.selected.iter().map(|s| s.name.clone()).collect())
                .unwrap_or_default();
            let first_url = t
                .release_assets
                .as_ref()
                .and_then(|a| a.selected.first())
                .and_then(|s| s.url.clone())
                .unwrap_or_else(|| t.repo_url.clone());

            let item_id = format!("tool:{}@{}", t.slug, version);
            let item = CatalogItem {
                id: item_id.clone(),
                item_type: "tool".into(),
                slug: t.slug.clone(),
                org,
                name: t.name,
                category: t.category,
                repo_id: t.repo,
                version: version.clone(),
                revision: version.clone(),
                family: "curated-ai-tool".into(),
                summary: t.summary,
                license: t.license,
                platforms_json: serde_json::to_string(&platforms).unwrap_or_else(|_| "[]".into()),
                formats_json: serde_json::to_string(&formats).unwrap_or_else(|_| "[]".into()),
                packages_json: serde_json::to_string(&packages).unwrap_or_else(|_| "[]".into()),
                upstream_status,
                trust_source: trust_source.clone(),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                tags_json: serde_json::to_string(&platforms).unwrap_or_else(|_| "[]".into()),
                source_adapter: "github_releases".into(),
                release_ts,
                min_vram_gb: 0.0,
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            };

            let variant = VariantRecord {
                id: format!("tool-{}-{}", t.slug, version),
                item_id,
                infohash_v1: None,
                infohash_v2: None,
                quant_label: Some(version),
                files_json: serde_json::to_string(&file_names).unwrap_or_else(|_| "[]".into()),
                size_bytes: total_size,
                est_vram_gb: 0.0,
                est_kv_gb_per_8k: 0.0,
                webseeds_json: if first_url.starts_with("http://") || first_url.starts_with("https://") {
                    serde_json::to_string(&vec![first_url.clone()]).unwrap_or_else(|_| "[]".into())
                } else {
                    "[]".into()
                },
                magnet_uri: first_url,
                magnet_v2_only: false,
                seeds: 0,
                leechers: 0,
                has_pickle: false,
                terms_gated: false,
                terms_accepted_at: None,
                trust_source,
                packing_version: None,
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                trust_json: serde_json::json!({
                    "upstream_release_only": true,
                    "hashes_published": t.release_assets.as_ref().map(|a| a.selected.iter().any(|x| x.sha256.is_some())).unwrap_or(false),
                    "has_attestation": has_attestation,
                    "has_signature": has_sig,
                    "archived": is_archived,
                    "repo_url": t.repo_url
                })
                .to_string(),
            };

            CatalogBundle {
                item,
                variants: vec![variant],
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Mimir's Dec 25 beta starter datasets (omog_datasets_starter_v2): 15 ungated datasets.
// ---------------------------------------------------------------------------

pub const STARTER_DATASETS_JSON: &str = include_str!("../../data/datasets-starter.json");

#[derive(Debug, Deserialize)]
struct DsRoot {
    datasets: Vec<DsRecord>,
}

#[derive(Debug, Deserialize)]
struct DsRecord {
    slug: String,
    repo_id: String,
    name: String,
    #[serde(default)]
    summary: String,
    category: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    last_modified_utc: Option<String>,
    #[serde(default)]
    terms_gated: bool,
    #[serde(default)]
    license_spdx: Option<String>,
    #[serde(default)]
    formats: Vec<String>,
    #[serde(default)]
    modalities: Vec<String>,
    #[serde(default)]
    torrents: Vec<DsTorrent>,
}

#[derive(Debug, Deserialize)]
struct DsTorrent {
    #[serde(default)]
    infohash_v1: Option<String>,
    magnet: String,
    #[serde(default)]
    pack_name: Option<String>,
    #[serde(default)]
    hubs: Vec<String>,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    seeders: Option<serde_json::Value>,
    #[serde(default)]
    openface_verified_org: Option<bool>,
}

fn max_seeders(v: Option<&serde_json::Value>) -> u32 {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
        Some(serde_json::Value::Object(m)) => m.values().filter_map(|x| x.as_u64()).max().unwrap_or(0) as u32,
        _ => 0,
    }
}

/// Loads the embedded starter datasets as catalog bundles (item_type = "dataset").
/// Datasets without a verified magnet are still listed, with no variants (metadata only).
pub fn load_starter_dataset_bundles() -> Vec<CatalogBundle> {
    let parsed: DsRoot = match serde_json::from_str(STARTER_DATASETS_JSON) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    parsed
        .datasets
        .into_iter()
        .map(|d| {
            let id = format!("dataset:{}", d.repo_id);
            let org = d.repo_id.split('/').next().unwrap_or("community").to_string();
            let verified_org = d.torrents.iter().any(|t| t.openface_verified_org == Some(true));
            let trust_source = if verified_org { "verified_org" } else { "unverified" }.to_string();
            let mut tags: Vec<String> = vec!["dataset".into(), d.category.clone()];
            tags.extend(d.modalities.iter().cloned());
            let best_seeds = d.torrents.iter().map(|t| max_seeders(t.seeders.as_ref())).max().unwrap_or(0);
            let mut badges: Vec<String> = Vec::new();
            if best_seeds > 0 {
                badges.push("swarm-seeded".into());
            }
            let item = CatalogItem {
                id: id.clone(),
                item_type: "dataset".into(),
                slug: d.slug.clone(),
                org,
                name: d.name.clone(),
                category: d.category.clone(),
                repo_id: d.repo_id.clone(),
                version: d.revision.chars().take(12).collect(),
                revision: d.revision.clone(),
                family: String::new(),
                summary: d.summary.clone(),
                license: d.license_spdx.clone().unwrap_or_default(),
                platforms_json: "[]".into(),
                formats_json: serde_json::to_string(&d.formats).unwrap_or_else(|_| "[]".into()),
                packages_json: "[]".into(),
                upstream_status: "active".into(),
                trust_source: trust_source.clone(),
                badges_json: serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into()),
                tags_json: serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into()),
                source_adapter: "starter-datasets".into(),
                release_ts: d.last_modified_utc.clone().unwrap_or_else(|| "2026-12-21T00:00:00Z".into()),
                min_vram_gb: 0.0,
                // Catalog listings are hub metadata; local vetting happens on download.
                vetting_status: "vetted".into(),
                likes: 0,
                hf_likes: 0,
                trending_score: 0.0,
                seeders: 0,
            };
            let variants = d
                .torrents
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let key = t
                        .infohash_v1
                        .clone()
                        .unwrap_or_else(|| format!("{i}"));
                    VariantRecord {
                        id: format!("ds-{}-{}", d.slug, &key[..key.len().min(12)]),
                        item_id: id.clone(),
                        infohash_v1: t.infohash_v1.clone(),
                        infohash_v2: None,
                        quant_label: t.pack_name.clone(),
                        files_json: "[]".into(),
                        size_bytes: t.size_bytes.unwrap_or(0),
                        est_vram_gb: 0.0,
                        est_kv_gb_per_8k: 0.0,
                        magnet_uri: t.magnet.clone(),
                        magnet_v2_only: false,
                        seeds: max_seeders(t.seeders.as_ref()),
                        leechers: 0,
                        has_pickle: false,
                        terms_gated: d.terms_gated,
                        terms_accepted_at: None,
                        trust_source: if t.openface_verified_org == Some(true) {
                            "verified_org".into()
                        } else if t.hubs.iter().any(|h| h == "openface" || h == "nostrface") {
                            "indexer_key".into()
                        } else {
                            "unverified".into()
                        },
                        packing_version: None,
                        webseeds_json: "[]".into(),
                        badges_json: "[]".into(),
                        trust_json: "{}".into(),
                    }
                })
                .collect();
            CatalogBundle { item, variants }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_14_starter_tools_including_renamed_repos_and_archived_heretic() {
        let bundles = load_starter_tool_bundles();
        assert_eq!(bundles.len(), 14);

        let opencode = bundles.iter().find(|b| b.item.slug == "opencode").unwrap();
        assert_eq!(opencode.item.repo_id, "anomalyco/opencode");
        assert_eq!(opencode.item.upstream_status, "active");

        let heretic = bundles.iter().find(|b| b.item.slug == "heretic").unwrap();
        assert_eq!(heretic.item.upstream_status, "archived");
        assert!(heretic.item.badges_json.contains("archived-upstream"));

        let llama = bundles.iter().find(|b| b.item.slug == "llama-cpp").unwrap();
        assert!(llama.item.packages_json.contains("llama.cpp-gfx1151"));
        assert!(llama.item.platforms_json.contains("vulkan"));
    }
}
