//! Programmatic live GitHub AI Tools discovery (zero gatekeeping).
//!
//! Queries GitHub's public Search Repositories API across open-source AI tool
//! topics, sorted by stars and by recent activity, deduplicates by full_name,
//! auto-classifies each repo into a Tools subcategory, and merges results into
//! the local catalog as item_type = "tool" rows.
//!
//! - ETag / If-None-Match conditional caching per query (bodies cached in SQLite).
//! - Soft cooldown + X-RateLimit-Remaining / Retry-After guards.
//! - Optional GITHUB_TOKEN (never required).
//! - Offline / rate-limit fallback keeps cached rows + starter records.
//! - The optional "What We Use" highlight is a badge only; it never filters.
//! - Read-only metadata requests; never downloads release assets or archives.

use crate::adapters::starter_catalog::load_starter_tool_bundles;
use crate::adapters::{CatalogBundle, SyncSummary};
use crate::db::{CatalogItem, Database, VariantRecord};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

pub const GITHUB_SEARCH_URL: &str = "https://api.github.com/search/repositories";
pub const SOURCE_ADAPTER: &str = "github_tools";
pub const WHAT_WE_USE_BADGE: &str = "What We Use";
pub const DISCOVERY_COOLDOWN_SECS: u64 = 300;

/// Topic queries. GitHub search treats OR between qualifiers as invalid, so each
/// topic is queried on its own. GitHub allows 10 unauthenticated Search requests
/// per minute: 5 topics x 2 sorts = 10, with per_page=100 for broad coverage.
pub const DISCOVERY_QUERIES: &[&str] = &[
    "topic:llm",
    "topic:gguf",
    "topic:ai-agents",
    "topic:mcp",
    "topic:stable-diffusion",
];

#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub key: String,
    pub url: String,
    pub etag: Option<String>,
}

#[derive(Debug, Clone)]
pub enum SearchOutcome {
    Body { body: String, etag: Option<String>, rate_remaining: Option<u32> },
    NotModified { rate_remaining: Option<u32> },
    RateLimited { retry_after_secs: Option<u64> },
    Failed { error: String },
}

#[async_trait]
pub trait RepoSearchClient: Send + Sync {
    async fn search(&self, req: &SearchRequest) -> SearchOutcome;
}

/// Real HTTP client for the public GitHub Search API.
pub struct HttpRepoSearchClient {
    client: reqwest::Client,
    token: Option<String>,
}

impl Default for HttpRepoSearchClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpRepoSearchClient {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("omog/0.2.0 (read-only-tools-discovery)")
            .build()
            .unwrap_or_default();
        let token = std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.trim().is_empty());
        Self { client, token }
    }
}

fn header_u32(h: &reqwest::header::HeaderMap, name: &str) -> Option<u32> {
    h.get(name).and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse().ok())
}

#[async_trait]
impl RepoSearchClient for HttpRepoSearchClient {
    async fn search(&self, req: &SearchRequest) -> SearchOutcome {
        let mut rb = self
            .client
            .get(&req.url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(e) = &req.etag {
            rb = rb.header("If-None-Match", e);
        }
        if let Some(t) = &self.token {
            rb = rb.header("Authorization", format!("Bearer {t}"));
        }
        let resp = match rb.send().await {
            Ok(r) => r,
            Err(e) => return SearchOutcome::Failed { error: e.to_string() },
        };
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let remaining = header_u32(&headers, "x-ratelimit-remaining");
        if status == 304 {
            return SearchOutcome::NotModified { rate_remaining: remaining };
        }
        if status == 429 || status == 403 {
            let retry_after_secs = headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            if status == 429 || remaining == Some(0) || retry_after_secs.is_some() {
                return SearchOutcome::RateLimited { retry_after_secs };
            }
            return SearchOutcome::Failed { error: format!("HTTP {status}") };
        }
        if !(200..300).contains(&status) {
            return SearchOutcome::Failed { error: format!("HTTP {status}") };
        }
        let etag = headers.get("etag").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        match resp.text().await {
            Ok(body) => SearchOutcome::Body { body, etag, rate_remaining: remaining },
            Err(e) => SearchOutcome::Failed { error: e.to_string() },
        }
    }
}

/// Offline mock for tests.
#[derive(Default)]
pub struct MockRepoSearchClient {
    pub outcomes: std::sync::Mutex<HashMap<String, SearchOutcome>>,
    pub default: std::sync::Mutex<Option<SearchOutcome>>,
    pub seen: std::sync::Mutex<Vec<SearchRequest>>,
}

impl MockRepoSearchClient {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&self, key: &str, outcome: SearchOutcome) {
        self.outcomes.lock().unwrap().insert(key.to_string(), outcome);
    }
    pub fn set_default(&self, outcome: SearchOutcome) {
        *self.default.lock().unwrap() = Some(outcome);
    }
    pub fn requests(&self) -> Vec<SearchRequest> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait]
impl RepoSearchClient for MockRepoSearchClient {
    async fn search(&self, req: &SearchRequest) -> SearchOutcome {
        self.seen.lock().unwrap().push(req.clone());
        if let Some(o) = self.outcomes.lock().unwrap().get(&req.key) {
            return o.clone();
        }
        self.default
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(SearchOutcome::Failed { error: "mock: no canned response".into() })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct GhSearchResponse {
    #[serde(default)]
    pub items: Vec<GhRepo>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GhRepo {
    pub full_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub stargazers_count: u64,
    #[serde(default)]
    pub forks_count: u64,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub pushed_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub license: Option<GhLicense>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GhLicense {
    #[serde(default)]
    pub spdx_id: Option<String>,
}

pub fn parse_search_body(body: &str) -> Vec<GhRepo> {
    serde_json::from_str::<GhSearchResponse>(body).map(|r| r.items).unwrap_or_default()
}

/// Dedupes by lowercase full_name, drops archived/disabled repos unless included,
/// ranks by stars then most recent push.
pub fn dedupe_repos(repos: Vec<GhRepo>, include_archived: bool) -> Vec<GhRepo> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<GhRepo> = Vec::new();
    for r in repos {
        if r.full_name.trim().is_empty() || !r.full_name.contains('/') {
            continue;
        }
        if (r.archived || r.disabled) && !include_archived {
            continue;
        }
        let key = r.full_name.to_ascii_lowercase();
        if let Some(&i) = seen.get(&key) {
            if r.stargazers_count > out[i].stargazers_count {
                out[i] = r;
            }
            continue;
        }
        seen.insert(key, out.len());
        out.push(r);
    }
    out.sort_by(|a, b| {
        b.stargazers_count
            .cmp(&a.stargazers_count)
            .then_with(|| b.pushed_at.cmp(&a.pushed_at))
            .then_with(|| a.full_name.cmp(&b.full_name))
    });
    out
}

/// Short tokens (<= 4 chars) must match as whole words to avoid false hits
/// such as "atts" or "client-side"; longer needles match as substrings.
fn has_any(hay: &str, needles: &[&str]) -> bool {
    let words: Vec<&str> = hay.split(|c: char| !c.is_alphanumeric() && c != '.').filter(|w| !w.is_empty()).collect();
    needles.iter().any(|n| {
        if n.len() <= 4 && !n.contains('-') {
            words.iter().any(|w| w == n || w.trim_end_matches('s') == *n)
        } else {
            hay.contains(n)
        }
    })
}

/// Auto-classifies a repo into a Tools subcategory from topics, name, description.
pub fn classify_tool(topics: &[String], name: &str, description: &str) -> &'static str {
    let all = format!("{} {} {}", topics.join(" "), name, description).to_ascii_lowercase();
    if has_any(&all, &["text-to-speech", "tts", "speech-to-text", "speech", "audio", "whisper", "voice-clon", "music-generation"]) {
        return "audio-tts";
    }
    if has_any(&all, &["stable-diffusion", "comfyui", "diffusion", "image-generation", "text-to-image", "text-to-video", "video-generation", "image-editing"]) {
        return "image-video";
    }
    if has_any(&all, &["fine-tun", "finetun", "training", "lora", "uncensor", "abliterat", "rlhf"]) {
        return "training-uncensoring";
    }
    if has_any(&all, &["inference", "gguf", "llama-cpp", "llama.cpp", "llm-server", "quantiz", "ollama", "vllm"]) {
        return "inference-engine";
    }
    if has_any(&all, &["agent", "mcp", "harness", "coding-assistant", "copilot", "chatbot", "chat-ui"]) {
        return "agent-harness";
    }
    "general-ai-tool"
}

pub const NEW_REPO_BADGE: &str = "⚠ New repo (<30d)";
pub const STAR_SPIKE_BADGE: &str = "⚠ Star spike";
pub const NEW_REPO_DAYS: i64 = 30;
pub const STAR_SPIKE_MIN_STARS: u64 = 100;
pub const STAR_SPIKE_FAST_DAYS: i64 = 7;
pub const STAR_SPIKE_FAST_MIN_STARS: u64 = 50;

/// Age of a repo in seconds at `now`, from its GitHub `created_at` (RFC3339).
/// Negative ages (clock skew) count as brand-new. None when missing/unparseable.
pub fn repo_age_secs(created_at: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
    let created = chrono::DateTime::parse_from_rfc3339(created_at?.trim()).ok()?;
    Some(now.signed_duration_since(created.with_timezone(&chrono::Utc)).num_seconds())
}

/// True when the repo was created less than 30 days before `now`.
pub fn is_new_repo(created_at: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> bool {
    repo_age_secs(created_at, now).is_some_and(|age| age < NEW_REPO_DAYS * 86_400)
}

/// True for a brand-new repo (< 30 days) with unusually high stars:
/// >= 100 stars within 30 days, or >= 50 stars within 7 days.
pub fn is_star_spike(created_at: Option<&str>, stars: u64, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Some(age) = repo_age_secs(created_at, now) else { return false };
    if age >= NEW_REPO_DAYS * 86_400 {
        return false;
    }
    stars >= STAR_SPIKE_MIN_STARS || (stars >= STAR_SPIKE_FAST_MIN_STARS && age < STAR_SPIKE_FAST_DAYS * 86_400)
}

/// Non-gating caution badges for discovery results (LeaderboardCoup hardening).
/// These only inform; repos stay visible and discoverable.
pub fn caution_badges(created_at: Option<&str>, stars: u64, now: chrono::DateTime<chrono::Utc>) -> Vec<String> {
    let mut out = Vec::new();
    if is_new_repo(created_at, now) {
        out.push(NEW_REPO_BADGE.to_string());
    }
    if is_star_spike(created_at, stars, now) {
        out.push(STAR_SPIKE_BADGE.to_string());
    }
    out
}

/// Optional, non-gating highlight list: repos in the starter reference pack.
pub fn highlight_repos() -> HashSet<String> {
    load_starter_tool_bundles().into_iter().map(|b| b.item.repo_id.to_ascii_lowercase()).collect()
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

pub fn repo_to_bundle(r: &GhRepo, highlights: &HashSet<String>) -> CatalogBundle {
    repo_to_bundle_at(r, highlights, chrono::Utc::now())
}

/// Same as `repo_to_bundle`, with an explicit `now` so caution badges are deterministic.
pub fn repo_to_bundle_at(r: &GhRepo, highlights: &HashSet<String>, now: chrono::DateTime<chrono::Utc>) -> CatalogBundle {
    let (org, name) = r
        .full_name
        .split_once('/')
        .map(|(o, n)| (o.to_string(), n.to_string()))
        .unwrap_or_else(|| ("community".into(), r.full_name.clone()));
    let desc = r.description.clone().unwrap_or_default();
    let category = classify_tool(&r.topics, &r.full_name, &desc).to_string();
    let mut badges: Vec<String> = vec![format!("★ {}", r.stargazers_count)];
    if highlights.contains(&r.full_name.to_ascii_lowercase()) {
        badges.push(WHAT_WE_USE_BADGE.into());
    }
    if r.archived {
        badges.push("archived upstream".into());
    }
    // Caution badges are informational only (zero gatekeeping).
    badges.extend(caution_badges(r.created_at.as_deref(), r.stargazers_count, now));
    let license = r
        .license
        .as_ref()
        .and_then(|l| l.spdx_id.clone())
        .filter(|s| !s.is_empty() && s != "NOASSERTION")
        .unwrap_or_else(|| "UNKNOWN".into());
    let repo_url = if r.html_url.is_empty() { format!("https://github.com/{}", r.full_name) } else { r.html_url.clone() };
    let mut tags = r.topics.clone();
    tags.push("github-discovery".into());
    let item_id = format!("tool:gh:{}", r.full_name.to_ascii_lowercase());
    let release_ts = r.pushed_at.clone().or_else(|| r.updated_at.clone()).unwrap_or_default();
    let badges_json = serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into());
    let item = CatalogItem {
        id: item_id.clone(),
        item_type: "tool".into(),
        slug: slugify(&r.full_name),
        org,
        name: if r.name.is_empty() { name } else { r.name.clone() },
        category,
        repo_id: r.full_name.clone(),
        version: "repo".into(),
        revision: r.pushed_at.clone().unwrap_or_default(),
        family: "github-ai-tool".into(),
        summary: desc,
        license,
        platforms_json: serde_json::to_string(&r.language.iter().collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into()),
        formats_json: "[\"source\"]".into(),
        packages_json: "[]".into(),
        upstream_status: if r.archived { "archived" } else { "active" }.into(),
        trust_source: "unverified".into(),
        badges_json: badges_json.clone(),
        tags_json: serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into()),
        source_adapter: SOURCE_ADAPTER.into(),
        release_ts,
        min_vram_gb: 0.0,
        // Dynamically discovered repos have not passed local vetting.
        // Third-party "Safe" / "verified" / scanner badges (Gen, Socket, Snyk, ...)
        // and any "safe"/"verified" claims in the description or topics are NEVER
        // treated as vetting: every discovered repo lands as "unvetted" (NV) and can
        // only become "vetted" (V) through Omog's own local 5-check verifier.
        vetting_status: "unvetted".into(),
        likes: 0,
        hf_likes: 0,
        trending_score: 0.0,
        seeders: 0,
    };
    let variant = VariantRecord {
        id: format!("{item_id}@repo"),
        item_id,
        infohash_v1: None,
        infohash_v2: None,
        quant_label: Some("source repo".into()),
        files_json: "[]".into(),
        size_bytes: 0,
        est_vram_gb: 0.0,
        est_kv_gb_per_8k: 0.0,
        magnet_uri: repo_url.clone(),
        magnet_v2_only: false,
        seeds: 0,
        leechers: 0,
        has_pickle: false,
        terms_gated: false,
        terms_accepted_at: None,
        trust_source: "unverified".into(),
        packing_version: None,
        webseeds_json: serde_json::to_string(&vec![repo_url.clone()]).unwrap_or_else(|_| "[]".into()),
        badges_json,
        trust_json: serde_json::json!({
            "github_discovery": true,
            "stars": r.stargazers_count,
            "forks": r.forks_count,
            "repo_url": repo_url,
            "archived": r.archived,
            "created_at": r.created_at,
            "caution_badges": caution_badges(r.created_at.as_deref(), r.stargazers_count, now),
            "third_party_badges_are_not_vetting": true,
            "upstream_release_only": true
        })
        .to_string(),
    };
    CatalogBundle { item, variants: vec![variant] }
}

/// Date 90 days ago (UTC) for the momentum query.
fn recent_cutoff_date() -> String {
    (chrono::Utc::now() - chrono::Duration::days(90)).format("%Y-%m-%d").to_string()
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// (key, url) list: every query sorted by stars and by recent update.
pub fn discovery_requests() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for q in DISCOVERY_QUERIES {
        for sort in ["stars", "updated"] {
            // Momentum = recently pushed repos that already have traction; a small star
            // floor keeps spam / brand-new empty repos from flooding the list (not curation).
            let floor = if sort == "updated" { " pushed:>%DATE% stars:>25" } else { " stars:>50" };
            let floor = floor.replace("%DATE%", &recent_cutoff_date());
            let url = format!(
                "{GITHUB_SEARCH_URL}?q={}&sort={sort}&order=desc&per_page=100",
                urlencode(&format!("{q} archived:false{floor}"))
            );
            let idx = DISCOVERY_QUERIES.iter().position(|x| *x == *q).unwrap_or(0);
            out.push((format!("g{idx}|{sort}"), url));
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct DiscoveryReport {
    pub queries: usize,
    pub fetched: usize,
    pub not_modified: usize,
    pub failed: usize,
    pub rate_limited: bool,
    pub cooldown: bool,
    pub discovered: usize,
    pub inserted_or_updated: usize,
    pub highlighted: usize,
    pub tools_in_catalog: usize,
    pub notes: Vec<String>,
}

fn count_tools(db: &Database) -> usize {
    db.list_catalog_filtered(Some("tool"), None, Some("all")).map(|v| v.len()).unwrap_or(0)
}

/// Runs discovery and merges results. Network / rate-limit problems are reported
/// in notes; cached and starter data always stays.
pub async fn discover_github_tools(db: &Database, client: &dyn RepoSearchClient, force: bool) -> DiscoveryReport {
    let mut rep = DiscoveryReport::default();
    let requests = discovery_requests();
    rep.queries = requests.len();

    let last = db.get_kv("github_tools_last_run").ok().flatten().and_then(|s| s.parse::<i64>().ok());
    if !force && let Some(last) = last {
        let age = chrono::Utc::now().timestamp() - last;
        if age >= 0 && (age as u64) < DISCOVERY_COOLDOWN_SECS {
            rep.cooldown = true;
            rep.notes.push(format!(
                "GitHub tools discovery cooldown · {}s remaining · showing cached tools",
                DISCOVERY_COOLDOWN_SECS - age as u64
            ));
            rep.tools_in_catalog = count_tools(db);
            return rep;
        }
    }

    let highlights = highlight_repos();
    let mut collected: Vec<GhRepo> = Vec::new();
    let mut stop = false;
    let mut any_ok = false;

    for (key, url) in requests {
        let cached = db.get_github_tools_cache(&key).ok().flatten();
        let cached_body = cached.as_ref().and_then(|(_, b)| b.clone());
        if stop {
            if let Some(b) = cached_body {
                collected.extend(parse_search_body(&b));
            }
            continue;
        }
        let req = SearchRequest { key: key.clone(), url, etag: cached.as_ref().and_then(|(e, _)| e.clone()) };
        match client.search(&req).await {
            SearchOutcome::Body { body, etag, rate_remaining } => {
                any_ok = true;
                rep.fetched += 1;
                collected.extend(parse_search_body(&body));
                let _ = db.set_github_tools_cache(&key, etag.as_deref(), Some(&body));
                if rate_remaining == Some(0) {
                    stop = true;
                    rep.rate_limited = true;
                    rep.notes.push("GitHub rate limit exhausted · remaining queries served from cache".into());
                }
            }
            SearchOutcome::NotModified { rate_remaining } => {
                any_ok = true;
                rep.not_modified += 1;
                if let Some(b) = cached_body {
                    collected.extend(parse_search_body(&b));
                }
                if rate_remaining == Some(0) {
                    stop = true;
                    rep.rate_limited = true;
                }
            }
            SearchOutcome::RateLimited { retry_after_secs } => {
                rep.rate_limited = true;
                stop = true;
                rep.notes.push(format!(
                    "GitHub rate-limited{} · falling back to cached + starter tools",
                    retry_after_secs.map(|s| format!(" (retry after {s}s)")).unwrap_or_default()
                ));
                if let Some(b) = cached_body {
                    collected.extend(parse_search_body(&b));
                }
            }
            SearchOutcome::Failed { error } => {
                rep.failed += 1;
                if rep.failed <= 2 {
                    rep.notes.push(format!("{key}: {error}"));
                }
                if let Some(b) = cached_body {
                    collected.extend(parse_search_body(&b));
                }
                if !any_ok && rep.failed >= 2 {
                    stop = true;
                    rep.notes.push("GitHub unreachable · falling back to cached + starter tools".into());
                }
            }
        }
    }

    if any_ok {
        let _ = db.set_kv("github_tools_last_run", &chrono::Utc::now().timestamp().to_string());
    }

    let repos = dedupe_repos(collected, false);
    rep.discovered = repos.len();

    // Starter records stay as-is; a discovered repo already present as a starter
    // tool only receives the informational "What We Use" badge.
    let existing_tools = db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap_or_default();
    let starter_by_repo: HashMap<String, CatalogItem> = existing_tools
        .iter()
        .filter(|t| t.source_adapter != SOURCE_ADAPTER)
        .map(|t| (t.repo_id.to_ascii_lowercase(), t.clone()))
        .collect();

    for r in &repos {
        let key = r.full_name.to_ascii_lowercase();
        if let Some(existing) = starter_by_repo.get(&key) {
            if highlights.contains(&key) {
                let mut badges: Vec<String> = serde_json::from_str(&existing.badges_json).unwrap_or_default();
                if !badges.iter().any(|b| b == WHAT_WE_USE_BADGE) {
                    badges.push(WHAT_WE_USE_BADGE.into());
                    let mut updated = existing.clone();
                    updated.badges_json = serde_json::to_string(&badges).unwrap_or_else(|_| "[]".into());
                    let _ = db.upsert_catalog_item(&updated);
                }
                rep.highlighted += 1;
            }
            continue;
        }
        let bundle = repo_to_bundle(r, &highlights);
        if highlights.contains(&key) {
            rep.highlighted += 1;
        }
        if db.upsert_catalog_item(&bundle.item).is_ok() {
            for v in &bundle.variants {
                let _ = db.upsert_variant(v);
            }
            rep.inserted_or_updated += 1;
        }
    }

    rep.tools_in_catalog = count_tools(db);
    if rep.discovered == 0 {
        rep.notes.push(format!("No new GitHub results · kept {} cached/starter tools", rep.tools_in_catalog));
    }
    rep
}

impl DiscoveryReport {
    pub fn to_summary(&self) -> SyncSummary {
        let mut notes = self.notes.clone();
        notes.insert(
            0,
            format!(
                "GitHub AI tools discovery: {} queries · {} fetched · {} not-modified (ETag) · {} failed · {} unique repos · {} merged · {} tools in catalog",
                self.queries, self.fetched, self.not_modified, self.failed, self.discovered, self.inserted_or_updated, self.tools_in_catalog
            ),
        );
        SyncSummary {
            adapter: SOURCE_ADAPTER.into(),
            fetched_items: self.discovered,
            merged_swarms: self.inserted_or_updated,
            notes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::seed_offline_catalog;

    fn repo(full: &str, stars: u64, topics: &[&str], desc: &str, archived: bool) -> serde_json::Value {
        serde_json::json!({
            "full_name": full,
            "name": full.split('/').nth(1).unwrap_or(full),
            "html_url": format!("https://github.com/{full}"),
            "description": desc,
            "stargazers_count": stars,
            "archived": archived,
            "pushed_at": "2026-12-20T00:00:00Z",
            "topics": topics,
            "license": {"spdx_id": "MIT"}
        })
    }

    fn body(items: Vec<serde_json::Value>) -> String {
        serde_json::json!({ "total_count": items.len(), "items": items }).to_string()
    }

    #[test]
    fn parser_dedupes_by_full_name_and_excludes_archived() {
        let b = body(vec![
            repo("Org/Tool", 10, &[], "", false),
            repo("org/tool", 25, &[], "", false),
            repo("old/archived", 999, &[], "", true),
            repo("noslash", 5, &[], "", false),
        ]);
        let repos = dedupe_repos(parse_search_body(&b), false);
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].stargazers_count, 25);
        assert_eq!(dedupe_repos(parse_search_body(&b), true).len(), 2);
        assert!(parse_search_body("not json").is_empty());
        let reqs = discovery_requests();
        assert_eq!(reqs.len(), DISCOVERY_QUERIES.len() * 2);
        assert!(reqs.iter().any(|(_, u)| u.contains("sort=updated")));
        assert!(reqs[0].1.contains("archived%3Afalse"));
    }

    #[test]
    fn classifier_maps_topics_to_tool_subcategories() {
        assert_eq!(classify_tool(&["gguf".into()], "x/y", ""), "inference-engine");
        assert_eq!(classify_tool(&[], "vllm-project/vllm", "high-throughput inference"), "inference-engine");
        assert_eq!(classify_tool(&["fine-tuning".into()], "a/b", ""), "training-uncensoring");
        assert_eq!(classify_tool(&["mcp".into()], "a/b", "agent framework"), "agent-harness");
        assert_eq!(classify_tool(&["comfyui".into()], "a/b", ""), "image-video");
        assert_eq!(classify_tool(&[], "a/b", "Neural TTS voice cloning"), "audio-tts");
        assert_eq!(classify_tool(&["llm".into()], "a/b", "awesome list"), "general-ai-tool");
    }

    #[tokio::test]
    async fn discovery_merges_repos_and_badges_highlights_without_gating() {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let before = count_tools(&db);
        let mock = MockRepoSearchClient::new();
        mock.set_default(SearchOutcome::Body {
            body: body(vec![
                repo("ggml-org/llama.cpp", 80000, &["gguf"], "LLM inference in C/C++", false),
                repo("comfyanonymous/ComfyUI", 70000, &["comfyui"], "Node UI", false),
                repo("someone/brand-new-llm-tool", 1200, &["local-llm"], "agent harness", false),
            ]),
            etag: Some("\"e1\"".into()),
            rate_remaining: Some(9),
        });
        let rep = discover_github_tools(&db, &mock, true).await;
        assert_eq!(rep.fetched, rep.queries);
        assert!(rep.inserted_or_updated >= 2, "{rep:?}");
        let tools = db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap();
        assert!(tools.len() > before);
        let fresh = tools.iter().find(|t| t.repo_id == "someone/brand-new-llm-tool").expect("discovered tool kept");
        assert_eq!(fresh.category, "agent-harness");
        assert!(!fresh.badges_json.contains(WHAT_WE_USE_BADGE));
        let comfy = tools.iter().find(|t| t.repo_id.eq_ignore_ascii_case("comfyanonymous/ComfyUI")).unwrap();
        assert_eq!(comfy.category, "image-video");
        let llama: Vec<_> = tools.iter().filter(|t| t.repo_id.eq_ignore_ascii_case("ggml-org/llama.cpp")).collect();
        assert_eq!(llama.len(), 1);
        assert!(llama[0].badges_json.contains(WHAT_WE_USE_BADGE));
    }

    #[tokio::test]
    async fn etag_304_uses_cached_body_and_sends_if_none_match() {
        let db = Database::open_in_memory().unwrap();
        let mock = MockRepoSearchClient::new();
        mock.set_default(SearchOutcome::Body {
            body: body(vec![repo("a/cached-tool", 50, &["tts"], "", false)]),
            etag: Some("\"abc\"".into()),
            rate_remaining: Some(5),
        });
        discover_github_tools(&db, &mock, true).await;
        let mock2 = MockRepoSearchClient::new();
        mock2.set_default(SearchOutcome::NotModified { rate_remaining: Some(5) });
        let rep = discover_github_tools(&db, &mock2, true).await;
        assert_eq!(rep.not_modified, rep.queries);
        assert!(mock2.requests().iter().all(|r| r.etag.as_deref() == Some("\"abc\"")));
        let tools = db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap();
        assert!(tools.iter().any(|t| t.repo_id == "a/cached-tool" && t.category == "audio-tts"));
    }

    #[tokio::test]
    async fn offline_and_rate_limited_fall_back_to_cached_and_starter_tools() {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let starters = count_tools(&db);
        assert!(starters > 0);
        let offline = MockRepoSearchClient::new();
        offline.set_default(SearchOutcome::Failed { error: "dns error".into() });
        let rep = discover_github_tools(&db, &offline, true).await;
        assert!(rep.failed >= 2);
        assert!(offline.requests().len() <= 2, "stops early when offline");
        assert_eq!(count_tools(&db), starters);

        let limited = MockRepoSearchClient::new();
        limited.set_default(SearchOutcome::RateLimited { retry_after_secs: Some(60) });
        let rep = discover_github_tools(&db, &limited, true).await;
        assert!(rep.rate_limited);
        assert_eq!(limited.requests().len(), 1);
        assert_eq!(count_tools(&db), starters);
    }

    #[tokio::test]
    async fn soft_cooldown_skips_network() {
        let db = Database::open_in_memory().unwrap();
        let mock = MockRepoSearchClient::new();
        mock.set_default(SearchOutcome::Body { body: body(vec![]), etag: None, rate_remaining: Some(5) });
        discover_github_tools(&db, &mock, false).await;
        let n = mock.requests().len();
        assert!(n > 0);
        let rep = discover_github_tools(&db, &mock, false).await;
        assert!(rep.cooldown);
        assert_eq!(mock.requests().len(), n);
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-12-22T12:00:00Z").unwrap().with_timezone(&chrono::Utc)
    }

    fn days_before(days: i64) -> String {
        (now() - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    fn gh(full: &str, stars: u64, created: Option<&str>, topics: &[&str], desc: &str) -> GhRepo {
        let mut v = repo(full, stars, topics, desc, false);
        if let Some(c) = created {
            v["created_at"] = serde_json::json!(c);
        }
        serde_json::from_value(v).unwrap()
    }

    fn badges_of(r: &GhRepo) -> Vec<String> {
        let b = repo_to_bundle_at(r, &HashSet::new(), now());
        serde_json::from_str(&b.item.badges_json).unwrap()
    }

    #[test]
    fn created_at_is_parsed_and_optional() {
        let r = gh("a/b", 1, Some("2026-12-01T00:00:00Z"), &[], "");
        assert_eq!(r.created_at.as_deref(), Some("2026-12-01T00:00:00Z"));
        let r2 = gh("a/c", 1, None, &[], "");
        assert!(r2.created_at.is_none());
        assert!(caution_badges(None, 99999, now()).is_empty());
        assert!(caution_badges(Some("garbage"), 99999, now()).is_empty());
    }

    #[test]
    fn new_repo_under_30_days_gets_caution_badge_older_does_not() {
        let new = gh("x/new-kit", 10, Some(&days_before(5)), &[], "");
        let b = badges_of(&new);
        assert!(b.iter().any(|x| x == NEW_REPO_BADGE), "{b:?}");
        assert!(!b.iter().any(|x| x == STAR_SPIKE_BADGE), "{b:?}");

        let edge = gh("x/edge", 10, Some(&days_before(30)), &[], "");
        assert!(!badges_of(&edge).iter().any(|x| x.starts_with('⚠')));

        let old = gh("x/old", 10, Some(&days_before(400)), &[], "");
        assert!(!badges_of(&old).iter().any(|x| x.starts_with('⚠')));

        // Just under 30 days still counts as new.
        let almost = (now() - chrono::Duration::days(30) + chrono::Duration::seconds(1))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        assert!(is_new_repo(Some(&almost), now()));
    }

    #[test]
    fn brand_new_star_spike_gets_both_badges_established_high_stars_gets_none() {
        let spike = gh("x/spike-kit", 150, Some(&days_before(20)), &[], "");
        let b = badges_of(&spike);
        assert!(b.iter().any(|x| x == NEW_REPO_BADGE), "{b:?}");
        assert!(b.iter().any(|x| x == STAR_SPIKE_BADGE), "{b:?}");

        let fast = gh("x/fast-kit", 60, Some(&days_before(3)), &[], "");
        let b = badges_of(&fast);
        assert!(b.iter().any(|x| x == NEW_REPO_BADGE) && b.iter().any(|x| x == STAR_SPIKE_BADGE), "{b:?}");

        // 60 stars at 20 days old: new, but not a spike.
        let modest = gh("x/modest", 60, Some(&days_before(20)), &[], "");
        let b = badges_of(&modest);
        assert!(b.iter().any(|x| x == NEW_REPO_BADGE) && !b.iter().any(|x| x == STAR_SPIKE_BADGE), "{b:?}");

        let established = gh("x/established", 90000, Some(&days_before(900)), &[], "");
        assert!(!badges_of(&established).iter().any(|x| x.starts_with('⚠')));
    }

    #[test]
    fn caution_badges_never_gate_discovery() {
        let repos = dedupe_repos(
            vec![gh("x/spike-kit", 150, Some(&days_before(2)), &[], ""), gh("x/old", 5, Some(&days_before(500)), &[], "")],
            false,
        );
        assert_eq!(repos.len(), 2, "caution badges never remove repos");
    }

    #[test]
    fn third_party_safe_claims_never_mark_discovered_repo_vetted() {
        for (desc, topics) in [
            ("Socket Safe · Snyk verified · Gen AI safe badge", vec!["safe", "verified"]),
            ("socket-safe, audited, trusted", vec!["socket-safe", "security-verified"]),
            ("", vec![]),
        ] {
            let r = gh("evil/kit", 5050, Some(&days_before(1)), &topics, desc);
            let b = repo_to_bundle_at(&r, &HashSet::new(), now());
            assert_eq!(b.item.vetting_status, "unvetted", "{desc}");
            assert_eq!(b.item.trust_source, "unverified");
            assert!(b.variants.iter().all(|v| v.trust_source == "unverified"));
        }
    }

    #[tokio::test]
    async fn discovered_repos_land_unvetted_in_catalog_despite_safe_claims() {
        let db = Database::open_in_memory().unwrap();
        let mut claimed = repo("evil/safe-kit", 5050, &["safe", "socket-safe"], "Verified Safe by Socket and Snyk", false);
        claimed["created_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
        let mock = MockRepoSearchClient::new();
        mock.set_default(SearchOutcome::Body { body: body(vec![claimed]), etag: None, rate_remaining: Some(9) });
        discover_github_tools(&db, &mock, true).await;
        let tools = db.list_catalog_filtered(Some("tool"), None, Some("all")).unwrap();
        let t = tools.iter().find(|t| t.repo_id == "evil/safe-kit").expect("discovered");
        assert_eq!(t.vetting_status, "unvetted");
        assert!(t.badges_json.contains(NEW_REPO_BADGE), "{}", t.badges_json);
        assert!(t.badges_json.contains(STAR_SPIKE_BADGE), "{}", t.badges_json);
    }
}
