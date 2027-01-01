use crate::error::{OmogError, Result};
use crate::verify::QuarantineReport;
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[path = "db_hubs.rs"]
mod hubs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    /// "model" | "dataset" | "tool"
    pub item_type: String,
    pub slug: String,
    pub org: String,
    pub name: String,
    pub category: String,
    pub repo_id: String,
    pub version: String,
    pub revision: String,
    pub family: String,
    pub summary: String,
    pub license: String,
    pub platforms_json: String,
    pub formats_json: String,
    pub packages_json: String,
    /// "active" | "archived"
    pub upstream_status: String,
    /// verified_org | github_attestation | sigstore | minisign_publisher | indexer_key | unverified
    pub trust_source: String,
    pub badges_json: String,
    pub tags_json: String,
    pub source_adapter: String,
    pub release_ts: String,
    pub min_vram_gb: f32,
    /// "vetted" | "unvetted" | "quarantined"
    pub vetting_status: String,
    /// NIP-25 / hub-native likes count (e.g. NostrFace v0.6.0)
    #[serde(default)]
    pub likes: u32,
    /// Upstream Hugging Face likes count
    #[serde(default)]
    pub hf_likes: u32,
    /// Hub trending momentum score (e.g. NostrFace v0.6.0 /trending)
    #[serde(default)]
    pub trending_score: f32,
    /// Best live seeder count across variants for this catalog item
    #[serde(default)]
    pub seeders: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariantRecord {
    pub id: String,
    pub item_id: String,
    pub infohash_v1: Option<String>,
    pub infohash_v2: Option<String>,
    pub quant_label: Option<String>,
    pub files_json: String,
    pub size_bytes: u64,
    pub est_vram_gb: f32,
    pub est_kv_gb_per_8k: f32,
    pub magnet_uri: String,
    pub magnet_v2_only: bool,
    pub seeds: u32,
    pub leechers: u32,
    pub has_pickle: bool,
    pub terms_gated: bool,
    pub terms_accepted_at: Option<String>,
    pub trust_source: String,
    pub packing_version: Option<String>,
    pub webseeds_json: String,
    pub badges_json: String,
    pub trust_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRecord {
    pub id: String,
    pub variant_id: String,
    pub stage: String,
    pub target_tier: String,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes_total: u64,
    pub ratio: f64,
    pub seed_rule_id: Option<String>,
    /// "vetted" | "unvetted" | "quarantined"
    pub vetting_status: String,
    pub updated_ts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging_path: Option<String>,
    #[serde(default)]
    pub download_speed_bps: u64,
    #[serde(default)]
    pub upload_speed_bps: u64,
    #[serde(default)]
    pub peers: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_msg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quarantine_report: Option<QuarantineReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedRule {
    pub id: String,
    pub name: String,
    pub rare_seed_threshold: u32,
    pub max_ratio: f64,
    pub nvme_quota_gb: u64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentQueueItem {
    pub req_id: String,
    pub agent_id: String,
    pub reason: String,
    pub variant_id: String,
    pub fits_rig: bool,
    pub peer_health: String,
    pub trust_level: String,
    pub terms_gated: bool,
    pub terms_accepted_at: Option<String>,
    pub has_pickle: bool,
    pub status: String, // pending | approved | auto_approved | rejected
    pub created_ts: String,
    /// True when YOLO Mode auto-approved this request (approved_by == "yolo_auto").
    #[serde(default)]
    pub auto_approved: bool,
    /// Who approved it: "yolo_auto" for YOLO Mode, "user" for a manual approval, empty otherwise.
    #[serde(default)]
    pub approved_by: String,
    /// Human-readable note about the YOLO decision (e.g. why a request stayed pending).
    #[serde(default)]
    pub decision_note: String,
    /// Set when the request was staged while YOLO Mode was ON by a process other than the
    /// daemon (stdio MCP, CLI, TUI). The daemon picks these up and auto-approves them.
    #[serde(default)]
    pub yolo_requested: bool,
}

const QUEUE_COLS: &str = "req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level,      terms_gated, terms_accepted_at, has_pickle, status, created_ts, approved_by, decision_note, yolo_requested";

fn queue_item_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AgentQueueItem> {
    let approved_by: String = r.get(12)?;
    Ok(AgentQueueItem {
        req_id: r.get(0)?,
        agent_id: r.get(1)?,
        reason: r.get(2)?,
        variant_id: r.get(3)?,
        fits_rig: r.get::<_, i32>(4)? != 0,
        peer_health: r.get(5)?,
        trust_level: r.get(6)?,
        terms_gated: r.get::<_, i32>(7)? != 0,
        terms_accepted_at: r.get(8)?,
        has_pickle: r.get::<_, i32>(9)? != 0,
        status: r.get(10)?,
        created_ts: r.get(11)?,
        auto_approved: approved_by == "yolo_auto",
        approved_by,
        decision_note: r.get(13)?,
        yolo_requested: r.get::<_, i32>(14)? != 0,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub id: String,
    /// "model" | "dataset" | "tool"
    pub item_type: String,
    pub category: String,
    pub dest_path: String,
    pub verified_sha256: String,
    pub header_check: String,
    /// "vetted" | "unvetted" | "quarantined"
    pub vetting_status: String,
    pub ready_for_json: String,
    pub seeding_active: bool,
    pub added_ts: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnet_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quarantine_report: Option<QuarantineReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectView {
    pub item: CatalogItem,
    pub variants: Vec<VariantRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quarantine_report: Option<QuarantineReport>,
}

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

fn ensure_column(conn: &Connection, table: &str, col: &str, ddl: &str) {
    let mut stmt = match conn.prepare(&format!("PRAGMA table_info({table})")) {
        Ok(s) => s,
        Err(_) => return,
    };
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .ok()
        .map(|rows| rows.flatten().any(|name| name == col))
        .unwrap_or(false);
    if !exists {
        let _ = conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {ddl}"), []);
    }
}

/// A catalog row plus search relevance metadata (Web UI /v1/drops, TUI / search).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogSearchHit {
    #[serde(flatten)]
    pub item: CatalogItem,
    /// 0 = direct identity match (name/org/repo_id/slug/id), 1 = secondary field match.
    /// None when no search query is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_tier: Option<u8>,
    /// Human explanation such as "Matched in tags: unsloth"; only set for secondary hits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_reason: Option<String>,
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    haystack.to_lowercase().contains(needle_lower)
}

/// Parse a JSON array of strings; anything that is not a string array yields no terms,
/// so raw JSON syntax can never produce a match.
fn json_string_list(raw: &str) -> Vec<String> {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Array(arr)) => arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Ok(serde_json::Value::String(s)) => vec![s],
        _ => Vec::new(),
    }
}

/// Returns (tier, match_reason) if item matches needle_lower, else None.
fn classify_search_match(
    item: &CatalogItem,
    variant_terms: &[String],
    needle_lower: &str,
) -> Option<(u8, Option<String>)> {
    let id_body = item
        .id
        .split_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or(item.id.as_str());
    let direct = [
        item.name.as_str(),
        item.org.as_str(),
        item.repo_id.as_str(),
        item.slug.as_str(),
        id_body,
    ]
    .iter()
    .any(|f| contains_ci(f, needle_lower));
    if direct {
        return Some((0, None));
    }

    let mut reasons: Vec<String> = Vec::new();
    let tags = json_string_list(&item.tags_json);
    // Prefer an exact tag, then a plain tag, then a base_model: tag.
    let matching: Vec<&String> = tags
        .iter()
        .filter(|t| contains_ci(t, needle_lower))
        .collect();
    let best = matching
        .iter()
        .find(|t| t.to_lowercase() == needle_lower)
        .or_else(|| matching.iter().find(|t| !t.starts_with("base_model:")))
        .or_else(|| matching.first());
    if let Some(tag) = best {
        if let Some(rest) = tag.strip_prefix("base_model:") {
            let rest = rest.strip_prefix("quantized:").unwrap_or(rest);
            reasons.push(format!("Matched in base model: {rest}"));
        } else {
            reasons.push(format!("Matched in tags: {tag}"));
        }
    }
    if contains_ci(&item.summary, needle_lower) {
        reasons.push("Matched in summary".to_string());
    }
    if contains_ci(&item.category, needle_lower) {
        reasons.push(format!("Matched in category: {}", item.category));
    }
    if contains_ci(&item.family, needle_lower) {
        reasons.push(format!("Matched in family: {}", item.family));
    }
    if let Some(v) = variant_terms.iter().find(|v| contains_ci(v, needle_lower)) {
        reasons.push(format!("Matched in variant: {v}"));
    }
    if reasons.is_empty() {
        None
    } else {
        Some((1, Some(reasons.join(" · "))))
    }
}

/// Default vetting list filter (DESIGN-SPEC v2 section6): V = vetted.
pub const DEFAULT_VETTING_FILTER: &str = "vetted";

/// Normalizes a vetting filter from API query strings / CLI flags.
/// Missing or empty => "vetted" (V, the v2 default). Accepts A/all, V/vetted, NV/unvetted
/// (case-insensitive). Unknown values fall back to the default.
/// Default vetting list filter for a catalog request.
/// Search/catalog Tools defaults to A (all) so programmatically discovered GitHub
/// tools are visible without gatekeeping; Models, Datasets and All default to V.
/// An explicit vetting query value always wins. This only affects listing;
/// download/install and pre-seed vetting gates are unchanged.
pub fn default_vetting_for_kind(kind: Option<&str>, raw: Option<&str>) -> &'static str {
    let omitted = raw.map(|s| s.trim().is_empty()).unwrap_or(true);
    if omitted && matches!(kind.map(|k| k.trim().to_ascii_lowercase()).as_deref(), Some("tool") | Some("tools")) {
        return "all";
    }
    normalize_vetting_filter(raw)
}

pub fn normalize_vetting_filter(raw: Option<&str>) -> &'static str {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") => DEFAULT_VETTING_FILTER,
        Some("all") | Some("a") | Some("*") => "all",
        Some("vetted") | Some("v") => "vetted",
        Some("unvetted") | Some("nv") | Some("not_vetted") | Some("not-vetted") => "unvetted",
        Some("quarantined") => "quarantined",
        Some(_) => DEFAULT_VETTING_FILTER,
    }
}

/// A built-in starter feed whose URL (and possibly name/id) was replaced by a newer starter pack.
struct ReplacedStarterFeed {
    /// Current starter feed id.
    feed_id: &'static str,
    /// Current starter feed URL.
    new_url: &'static str,
    /// Current starter feed display name (stored as `news_items.source`).
    new_name: &'static str,
    /// Previous feed ids (if the id itself changed).
    old_ids: &'static [&'static str],
    /// Previous feed URLs.
    old_urls: &'static [&'static str],
    /// Previous display names (`news_items.source` values written by the old feed).
    old_names: &'static [&'static str],
}

/// Starter feeds replaced in later builds. Keep entries here so existing databases drop stale stories.
const REPLACED_STARTER_FEEDS: &[ReplacedStarterFeed] = &[ReplacedStarterFeed {
    // Mick, Dec 24, 2026: Policy starter feed swapped from Ars Technica Tech Policy to Ars Technica AI.
    feed_id: "ars-tech-policy",
    new_url: "https://arstechnica.com/ai/feed/",
    new_name: "Ars Technica AI",
    old_ids: &[],
    old_urls: &[
        "https://feeds.arstechnica.com/arstechnica/tech-policy",
        "https://arstechnica.com/tech-policy/feed/",
        "https://arstechnica.com/tech-policy/feed",
    ],
    old_names: &[
        "Ars Technica Tech Policy",
        "Ars Technica — Tech Policy",
        "Ars Technica – Tech Policy",
        "Ars Technica - Tech Policy",
    ],
}];

/// Startup sync for replaced starter feeds. Runs on every `Database::open` and is idempotent.
///
/// `news_items` has no feed_id column; stories are attributed by `source` (the feed display name).
/// So when a starter feed is replaced we delete:
/// - every story whose `source` is an old feed name or old feed id, and
/// - when the URL changed under the same id but the name did not, every story whose `source`
///   is the (unchanged) current name, but only while `news_feed_cache.last_url` still records
///   the old URL (after the next successful refresh `last_url` is the new URL, so fresh stories stay).
///
/// The old feed's cached ETag/Last-Modified validators and status row are dropped too, unless the
/// cache already records the new URL.
fn purge_replaced_starter_news(conn: &Connection) -> Result<()> {
    for r in REPLACED_STARTER_FEEDS {
        // Old names, old ids, and the current id (in case stories were ever attributed by id).
        for name in r.old_names.iter().chain(r.old_ids.iter()).chain(std::iter::once(&r.feed_id)) {
            conn.execute("DELETE FROM news_items WHERE source = ?1", params![name])?;
        }
        for old_id in r.old_ids {
            conn.execute("DELETE FROM news_feed_cache WHERE feed_id = ?1", params![old_id])?;
        }
        let last_url: Option<Option<String>> = conn
            .query_row(
                "SELECT last_url FROM news_feed_cache WHERE feed_id = ?1",
                params![r.feed_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        let Some(last_url) = last_url else { continue };
        let cached_is_new = last_url.as_deref() == Some(r.new_url);
        if cached_is_new {
            continue;
        }
        let cached_is_old = match last_url.as_deref() {
            Some(u) => r.old_urls.contains(&u),
            // Pre-`last_url` cache rows: the name/id purge above already ran; treat as old.
            None => true,
        };
        if cached_is_old {
            // Cache still records the old URL, so nothing under the current name can have come
            // from the new URL yet (covers a URL-only change that keeps the same name).
            conn.execute("DELETE FROM news_items WHERE source = ?1", params![r.new_name])?;
            conn.execute("DELETE FROM news_feed_cache WHERE feed_id = ?1", params![r.feed_id])?;
        }
    }
    purge_retired_starter_news(conn)?;
    Ok(())
}

/// A built-in starter feed that was removed entirely (not replaced).
struct RetiredStarterFeed {
    feed_id: &'static str,
    urls: &'static [&'static str],
    names: &'static [&'static str],
    /// Host of the retired feed; any cached feed URL or story URL on this host is purged.
    host: Option<&'static str>,
}

const RETIRED_STARTER_FEEDS: &[RetiredStarterFeed] = &[RetiredStarterFeed {
    // Mick, Dec 24, 2026: ChinaTalk dropped from the Policy starter feeds.
    feed_id: "chinatalk",
    urls: &[
        "https://www.chinatalk.media/feed",
        "https://www.chinatalk.media/feed/",
        "https://chinatalk.media/feed",
        "https://chinatalk.media/feed/",
    ],
    names: &["ChinaTalk"],
    host: Some("chinatalk.media"),
}];

/// Startup sync for retired starter feeds. Runs on every \`Database::open\` and is idempotent.
///
/// Drops the retired feed's `news_feed_cache` rows (its stored feed entry: validators + status) and
/// every `news_items` row attributed to it. A cache row is dropped when its `feed_id` is the retired
/// starter id, or when its `last_url` points at the retired feed's host. A story is dropped when its
/// `source` is the retired display name or feed id (case-insensitive), or when its `url` is on the
/// retired feed's host. User custom feeds live in `config.toml` under `custom-*` ids and are only
/// touched if they point at the retired host itself.
fn purge_retired_starter_news(conn: &Connection) -> Result<()> {
    for r in RETIRED_STARTER_FEEDS {
        conn.execute("DELETE FROM news_feed_cache WHERE feed_id = ?1", params![r.feed_id])?;
        for url in r.urls {
            conn.execute(
                "DELETE FROM news_feed_cache WHERE lower(COALESCE(last_url, '')) = lower(?1)",
                params![url],
            )?;
        }
        if let Some(host) = r.host {
            let like = format!("%{host}%");
            conn.execute(
                "DELETE FROM news_feed_cache WHERE lower(COALESCE(last_url, '')) LIKE ?1",
                params![like],
            )?;
            conn.execute("DELETE FROM news_items WHERE lower(url) LIKE ?1", params![like])?;
        }
        for name in r.names.iter().chain(std::iter::once(&r.feed_id)) {
            conn.execute(
                "DELETE FROM news_items WHERE lower(trim(source)) = lower(?1)",
                params![name],
            )?;
        }
    }
    Ok(())
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS catalog_items (
                id TEXT PRIMARY KEY,
                asset_type TEXT NOT NULL DEFAULT 'model',
                item_type TEXT NOT NULL DEFAULT 'model',
                slug TEXT NOT NULL DEFAULT '',
                org TEXT NOT NULL,
                name TEXT NOT NULL,
                category TEXT NOT NULL DEFAULT 'llm',
                repo_id TEXT NOT NULL DEFAULT '',
                version TEXT NOT NULL DEFAULT '',
                revision TEXT NOT NULL DEFAULT '',
                family TEXT NOT NULL DEFAULT '',
                summary TEXT NOT NULL DEFAULT '',
                license TEXT NOT NULL DEFAULT 'UNKNOWN',
                platforms_json TEXT NOT NULL DEFAULT '[]',
                formats_json TEXT NOT NULL DEFAULT '[]',
                packages_json TEXT NOT NULL DEFAULT '[]',
                upstream_status TEXT NOT NULL DEFAULT 'active',
                trust_source TEXT NOT NULL DEFAULT 'unverified',
                badges_json TEXT NOT NULL DEFAULT '[]',
                tags_json TEXT NOT NULL DEFAULT '[]',
                source_adapter TEXT NOT NULL DEFAULT 'local',
                release_ts TEXT NOT NULL DEFAULT '',
                min_vram_gb REAL NOT NULL DEFAULT 0.0,
                vetting_status TEXT NOT NULL DEFAULT 'vetted',
                likes INTEGER NOT NULL DEFAULT 0,
                hf_likes INTEGER NOT NULL DEFAULT 0,
                trending_score REAL NOT NULL DEFAULT 0.0,
                seeders INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS variants (
                id TEXT PRIMARY KEY,
                item_id TEXT NOT NULL REFERENCES catalog_items(id) ON DELETE CASCADE,
                infohash_v1 TEXT,
                infohash_v2 TEXT,
                quant_label TEXT,
                files_json TEXT NOT NULL DEFAULT '[]',
                size_bytes INTEGER NOT NULL DEFAULT 0,
                est_vram_gb REAL NOT NULL DEFAULT 0.0,
                est_kv_gb_per_8k REAL NOT NULL DEFAULT 0.0,
                magnet_uri TEXT NOT NULL DEFAULT '',
                magnet_v2_only INTEGER NOT NULL DEFAULT 0,
                seeds INTEGER NOT NULL DEFAULT 0,
                leechers INTEGER NOT NULL DEFAULT 0,
                has_pickle INTEGER NOT NULL DEFAULT 0,
                terms_gated INTEGER NOT NULL DEFAULT 0,
                terms_accepted_at TEXT,
                trust_source TEXT NOT NULL DEFAULT 'unverified',
                packing_version TEXT,
                webseeds_json TEXT NOT NULL DEFAULT '[]',
                badges_json TEXT NOT NULL DEFAULT '[]',
                trust_json TEXT NOT NULL DEFAULT '{}'
            );

            CREATE TABLE IF NOT EXISTS transfers (
                id TEXT PRIMARY KEY,
                variant_id TEXT NOT NULL,
                stage TEXT NOT NULL,
                target_tier TEXT NOT NULL,
                progress_bytes INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL DEFAULT 0,
                uploaded_bytes_total INTEGER NOT NULL DEFAULT 0,
                ratio REAL NOT NULL DEFAULT 0.0,
                seed_rule_id TEXT,
                vetting_status TEXT NOT NULL DEFAULT 'vetted',
                updated_ts TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS seed_rules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                rare_seed_threshold INTEGER NOT NULL DEFAULT 5,
                max_ratio REAL NOT NULL DEFAULT 3.0,
                nvme_quota_gb INTEGER NOT NULL DEFAULT 500,
                enabled INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS agent_queue (
                req_id TEXT PRIMARY KEY,
                agent_id TEXT NOT NULL,
                reason TEXT NOT NULL,
                variant_id TEXT NOT NULL,
                fits_rig INTEGER NOT NULL DEFAULT 1,
                peer_health TEXT NOT NULL DEFAULT 'unknown',
                trust_level TEXT NOT NULL DEFAULT 'unverified',
                terms_gated INTEGER NOT NULL DEFAULT 0,
                terms_accepted_at TEXT,
                has_pickle INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'pending',
                created_ts TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS library_entries (
                id TEXT PRIMARY KEY,
                asset_type TEXT NOT NULL DEFAULT 'model',
                item_type TEXT NOT NULL DEFAULT 'model',
                category TEXT NOT NULL,
                dest_path TEXT NOT NULL,
                verified_sha256 TEXT NOT NULL,
                header_check TEXT NOT NULL,
                vetting_status TEXT NOT NULL DEFAULT 'vetted',
                ready_for_json TEXT NOT NULL DEFAULT '[]',
                seeding_active INTEGER NOT NULL DEFAULT 0,
                added_ts TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS quarantine_reports (
                transfer_id TEXT PRIMARY KEY,
                failing_file TEXT NOT NULL,
                check_name TEXT NOT NULL,
                severity TEXT NOT NULL,
                reason TEXT NOT NULL,
                remediation_steps_json TEXT NOT NULL DEFAULT '[]',
                quarantined_at TEXT NOT NULL
            );


            CREATE TABLE IF NOT EXISTS news_items (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL CHECK (kind IN ('models', 'tools', 'datasets', 'policy')),
                source TEXT NOT NULL,
                title TEXT NOT NULL,
                url TEXT NOT NULL DEFAULT '',
                summary TEXT NOT NULL DEFAULT '',
                published_ts TEXT NOT NULL,
                is_breaking INTEGER NOT NULL DEFAULT 0,
                read_at TEXT,
                fetched_ts TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_news_items_kind_published ON news_items(kind, published_ts);

            CREATE TABLE IF NOT EXISTS news_feed_cache (
                feed_id TEXT PRIMARY KEY,
                etag TEXT,
                last_modified TEXT,
                fetched_ts TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_variants_infohash_v1 ON variants(infohash_v1);
            CREATE INDEX IF NOT EXISTS idx_variants_infohash_v2 ON variants(infohash_v2);

            CREATE TABLE IF NOT EXISTS github_tools_cache (
                query_key TEXT PRIMARY KEY,
                etag TEXT,
                body TEXT,
                fetched_ts TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS omog_kv (
                k TEXT PRIMARY KEY,
                v TEXT NOT NULL
            );
            "#,
        )?;

        // Idempotent upgrades for existing Milestone 1 SQLite databases
        ensure_column(&conn, "catalog_items", "item_type", "TEXT NOT NULL DEFAULT 'model'");
        ensure_column(&conn, "news_feed_cache", "last_status", "TEXT NOT NULL DEFAULT 'ok'");
        ensure_column(&conn, "news_feed_cache", "last_error", "TEXT");
        ensure_column(&conn, "news_feed_cache", "last_items", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "news_feed_cache", "last_url", "TEXT");
        ensure_column(&conn, "catalog_items", "slug", "TEXT NOT NULL DEFAULT ''");
        ensure_column(&conn, "catalog_items", "category", "TEXT NOT NULL DEFAULT 'llm'");
        ensure_column(&conn, "catalog_items", "repo_id", "TEXT NOT NULL DEFAULT ''");
        ensure_column(&conn, "catalog_items", "version", "TEXT NOT NULL DEFAULT ''");
        ensure_column(&conn, "catalog_items", "revision", "TEXT NOT NULL DEFAULT ''");
        ensure_column(&conn, "catalog_items", "platforms_json", "TEXT NOT NULL DEFAULT '[]'");
        ensure_column(&conn, "catalog_items", "formats_json", "TEXT NOT NULL DEFAULT '[]'");
        ensure_column(&conn, "catalog_items", "packages_json", "TEXT NOT NULL DEFAULT '[]'");
        ensure_column(&conn, "catalog_items", "upstream_status", "TEXT NOT NULL DEFAULT 'active'");
        ensure_column(&conn, "catalog_items", "trust_source", "TEXT NOT NULL DEFAULT 'unverified'");
        ensure_column(&conn, "catalog_items", "badges_json", "TEXT NOT NULL DEFAULT '[]'");
        ensure_column(&conn, "catalog_items", "vetting_status", "TEXT NOT NULL DEFAULT 'vetted'");
        ensure_column(&conn, "catalog_items", "likes", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "catalog_items", "hf_likes", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "catalog_items", "trending_score", "REAL NOT NULL DEFAULT 0.0");
        ensure_column(&conn, "catalog_items", "seeders", "INTEGER NOT NULL DEFAULT 0");
        let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_variants_ih1 ON variants(lower(infohash_v1))", []);
        let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_variants_ih2 ON variants(lower(infohash_v2))", []);
        let _ = conn.execute("CREATE INDEX IF NOT EXISTS idx_variants_item_id ON variants(item_id)", []);

        ensure_column(&conn, "variants", "magnet_v2_only", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "variants", "terms_accepted_at", "TEXT");
        ensure_column(&conn, "variants", "trust_source", "TEXT NOT NULL DEFAULT 'unverified'");
        ensure_column(&conn, "variants", "packing_version", "TEXT");
        ensure_column(&conn, "variants", "webseeds_json", "TEXT NOT NULL DEFAULT '[]'");
        ensure_column(&conn, "variants", "badges_json", "TEXT NOT NULL DEFAULT '[]'");

        ensure_column(&conn, "transfers", "vetting_status", "TEXT NOT NULL DEFAULT 'vetted'");
        ensure_column(&conn, "transfers", "engine_id", "TEXT");
        ensure_column(&conn, "transfers", "staging_path", "TEXT");
        ensure_column(&conn, "transfers", "download_speed_bps", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "transfers", "upload_speed_bps", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "transfers", "peers", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "transfers", "error_msg", "TEXT");
        ensure_column(&conn, "agent_queue", "terms_accepted_at", "TEXT");
        ensure_column(&conn, "agent_queue", "approved_by", "TEXT NOT NULL DEFAULT ''");
        ensure_column(&conn, "agent_queue", "decision_note", "TEXT NOT NULL DEFAULT ''");
        ensure_column(&conn, "agent_queue", "yolo_requested", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "library_entries", "item_type", "TEXT NOT NULL DEFAULT 'model'");
        ensure_column(&conn, "library_entries", "vetting_status", "TEXT NOT NULL DEFAULT 'vetted'");
        ensure_column(&conn, "library_entries", "seed_engine_id", "TEXT");
        ensure_column(&conn, "library_entries", "seed_fingerprint", "TEXT");
        ensure_column(&conn, "library_entries", "size_bytes", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "library_entries", "torrent_path", "TEXT");
        ensure_column(&conn, "library_entries", "magnet_uri", "TEXT");

        // Starter feed replacements: purge stories + validators left by a retired feed URL/name/id.
        purge_replaced_starter_news(&conn)?;

        // Default Give-Back seed rule is strictly OFF (opt-in) by default!
        conn.execute(
            r#"
            INSERT OR IGNORE INTO seed_rules (id, name, rare_seed_threshold, max_ratio, nvme_quota_gb, enabled)
            VALUES ('give-back-endangered', 'Give-Back Endangered Swarms (<5 seeds)', 5, 3.0, 500, 0)
            "#,
            [],
        )?;

        Ok(())
    }

    fn upsert_catalog_item_conn(conn: &Connection, item: &CatalogItem) -> Result<()> {
        let preserved = hubs::preserve_on_existing_upsert(conn, item)?;
        let item = preserved.as_ref().unwrap_or(item);
        let legacy_type = if item.item_type == "tool" { "tool" } else { "weight" };
        conn.execute(
            r#"
            INSERT INTO catalog_items (
                id, asset_type, item_type, slug, org, name, category, repo_id, version, revision,
                family, summary, license, platforms_json, formats_json, packages_json,
                upstream_status, trust_source, badges_json, tags_json, source_adapter,
                release_ts, min_vram_gb, vetting_status, likes, hf_likes, trending_score, seeders
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21,
                ?22, ?23, ?24, ?25, ?26, ?27, ?28
            )
            ON CONFLICT(id) DO UPDATE SET
                item_type = excluded.item_type,
                slug = excluded.slug,
                org = excluded.org,
                name = excluded.name,
                category = excluded.category,
                repo_id = excluded.repo_id,
                version = excluded.version,
                revision = excluded.revision,
                family = excluded.family,
                summary = excluded.summary,
                license = excluded.license,
                platforms_json = excluded.platforms_json,
                formats_json = excluded.formats_json,
                packages_json = excluded.packages_json,
                upstream_status = excluded.upstream_status,
                trust_source = excluded.trust_source,
                badges_json = excluded.badges_json,
                tags_json = excluded.tags_json,
                source_adapter = excluded.source_adapter,
                release_ts = excluded.release_ts,
                min_vram_gb = excluded.min_vram_gb,
                vetting_status = excluded.vetting_status,
                likes = excluded.likes,
                hf_likes = excluded.hf_likes,
                trending_score = excluded.trending_score,
                seeders = excluded.seeders
            "#,
            params![
                item.id,
                legacy_type,
                item.item_type,
                item.slug,
                item.org,
                item.name,
                item.category,
                item.repo_id,
                item.version,
                item.revision,
                item.family,
                item.summary,
                item.license,
                item.platforms_json,
                item.formats_json,
                item.packages_json,
                item.upstream_status,
                item.trust_source,
                item.badges_json,
                item.tags_json,
                item.source_adapter,
                item.release_ts,
                item.min_vram_gb,
                item.vetting_status,
                item.likes,
                item.hf_likes,
                item.trending_score,
                item.seeders,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_catalog_item(&self, item: &CatalogItem) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        Self::upsert_catalog_item_conn(&conn, item)
    }

    /// Upserts a variant, deduplicating by `infohash_v1` or `infohash_v2` across hubs (MPS v1.1 merge).
    /// Returns `true` if merged into an existing cross-hub swarm entry.
    pub fn upsert_variant(&self, v: &VariantRecord) -> Result<bool> {
        let conn = self.conn.lock().expect("db lock poisoned");
        Self::upsert_variant_conn(&conn, v)
    }

    /// Transactional batch upsert for large catalog syncs (e.g. NostrFace v0.6.0 ~3,750 archives).
    /// Returns (items_upserted, merged_swarms).
    pub fn upsert_catalog_bundles(
        &self,
        bundles: &[crate::adapters::CatalogBundle],
    ) -> Result<(usize, usize)> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let mut merged = 0usize;
        let run = (|| -> Result<()> {
            for b in bundles {
                if let Some(target) = hubs::redirect_existing_bundle(&conn, b)? {
                    merged += hubs::attach_existing_hub(&conn, &target, b)?;
                    continue;
                }
                Self::upsert_catalog_item_conn(&conn, &b.item)?;
                for v in &b.variants {
                    if Self::upsert_variant_conn(&conn, v)? {
                        merged += 1;
                    }
                }
            }
            Ok(())
        })();
        match run {
            Ok(()) => {
                conn.execute_batch("COMMIT;")?;
                Ok((bundles.len(), merged))
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    fn upsert_variant_conn(conn: &Connection, v: &VariantRecord) -> Result<bool> {
        let preserved = hubs::preserve_variant_pages(conn, v)?;
        let v = preserved.as_ref().unwrap_or(v);

        // Check cross-hub infohash deduplication
        let existing_id: Option<String> = if let Some(ref ih1) = v.infohash_v1
            && !ih1.is_empty()
        {
            conn.query_row(
                "SELECT id FROM variants WHERE lower(infohash_v1) = lower(?1) LIMIT 1",
                params![ih1],
                |r| r.get(0),
            )
            .optional()?
        } else if let Some(ref ih2) = v.infohash_v2
            && !ih2.is_empty()
        {
            conn.query_row(
                "SELECT id FROM variants WHERE lower(infohash_v2) = lower(?1) LIMIT 1",
                params![ih2],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };

        if let Some(target_id) = existing_id
            && target_id != v.id
        {
            conn.execute(
                r#"
                UPDATE variants
                SET seeds = MAX(seeds, ?2),
                    leechers = MAX(leechers, ?3),
                    infohash_v2 = COALESCE(infohash_v2, ?4),
                    packing_version = COALESCE(packing_version, ?5)
                WHERE id = ?1
                "#,
                params![target_id, v.seeds, v.leechers, v.infohash_v2, v.packing_version],
            )?;
            return Ok(true);
        }

        conn.execute(
            r#"
            INSERT INTO variants (
                id, item_id, infohash_v1, infohash_v2, quant_label, files_json, size_bytes,
                est_vram_gb, est_kv_gb_per_8k, magnet_uri, magnet_v2_only, seeds, leechers,
                has_pickle, terms_gated, terms_accepted_at, trust_source, packing_version,
                webseeds_json, badges_json, trust_json
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17, ?18,
                ?19, ?20, ?21
            )
            ON CONFLICT(id) DO UPDATE SET
                infohash_v1 = excluded.infohash_v1,
                infohash_v2 = excluded.infohash_v2,
                quant_label = excluded.quant_label,
                files_json = excluded.files_json,
                size_bytes = excluded.size_bytes,
                est_vram_gb = excluded.est_vram_gb,
                est_kv_gb_per_8k = excluded.est_kv_gb_per_8k,
                magnet_uri = excluded.magnet_uri,
                magnet_v2_only = excluded.magnet_v2_only,
                seeds = excluded.seeds,
                leechers = excluded.leechers,
                has_pickle = excluded.has_pickle,
                terms_gated = excluded.terms_gated,
                terms_accepted_at = COALESCE(variants.terms_accepted_at, excluded.terms_accepted_at),
                trust_source = excluded.trust_source,
                packing_version = excluded.packing_version,
                webseeds_json = excluded.webseeds_json,
                badges_json = excluded.badges_json,
                trust_json = excluded.trust_json
            "#,
            params![
                v.id,
                v.item_id,
                v.infohash_v1,
                v.infohash_v2,
                v.quant_label,
                v.files_json,
                v.size_bytes as i64,
                v.est_vram_gb,
                v.est_kv_gb_per_8k,
                v.magnet_uri,
                v.magnet_v2_only as i32,
                v.seeds,
                v.leechers,
                v.has_pickle as i32,
                v.terms_gated as i32,
                v.terms_accepted_at,
                v.trust_source,
                v.packing_version,
                v.webseeds_json,
                v.badges_json,
                v.trust_json,
            ],
        )?;
        Ok(false)
    }

    pub fn list_catalog(
        &self,
        item_type: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<CatalogItem>> {
        self.list_catalog_filtered(item_type, query, None)
    }

    pub fn list_catalog_filtered(
        &self,
        item_type: Option<&str>,
        query: Option<&str>,
        vetting_filter: Option<&str>,
    ) -> Result<Vec<CatalogItem>> {
        Ok(self
            .search_catalog_filtered(item_type, query, vetting_filter)?
            .into_iter()
            .map(|hit| hit.item)
            .collect())
    }

    /// Same filters as list_catalog_filtered, but each row carries its search
    /// relevance tier and a "Matched in: ..." explanation for secondary-field hits.
    ///
    /// Ranking while a query is active:
    /// - tier 0 (direct): query appears in a visible identity field: name, org, repo_id,
    ///   slug, or the id without its model:/dataset:/tool: type prefix.
    /// - tier 1 (secondary): query appears only in tags, summary, category, family, or a
    ///   variant's quant label / file names.
    ///
    /// Within each tier the default order (release_ts DESC, name ASC) is preserved.
    /// Raw internal JSON blobs (badges, platforms, packages, trust, magnets, webseeds) and
    /// the id type prefix are never searched.
    pub fn search_catalog_filtered(
        &self,
        item_type: Option<&str>,
        query: Option<&str>,
        vetting_filter: Option<&str>,
    ) -> Result<Vec<CatalogSearchHit>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut sql = String::from(
            "SELECT id, item_type, slug, org, name, category, repo_id, version, revision,
                    family, summary, license, platforms_json, formats_json, packages_json,
                    upstream_status, trust_source, badges_json, tags_json, source_adapter,
                    release_ts, min_vram_gb, vetting_status,
                    likes, hf_likes, trending_score, seeders
             FROM catalog_items WHERE 1=1",
        );
        let mut bind_vals: Vec<String> = Vec::new();
        if let Some(t) = item_type {
            let norm = match t {
                "weight" => "model",
                other => other,
            };
            if norm != "all" && !norm.is_empty() {
                sql.push_str(" AND item_type = ?");
                bind_vals.push(norm.to_string());
            }
        }
        if let Some(vf) = vetting_filter
            && vf != "all"
            && !vf.is_empty()
        {
            sql.push_str(" AND vetting_status = ?");
            bind_vals.push(vf.to_string());
        }
        sql.push_str(" ORDER BY release_ts DESC, name ASC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind_vals.iter()), |r| {
            Ok(CatalogItem {
                id: r.get(0)?,
                item_type: r.get(1)?,
                slug: r.get(2)?,
                org: r.get(3)?,
                name: r.get(4)?,
                category: r.get(5)?,
                repo_id: r.get(6)?,
                version: r.get(7)?,
                revision: r.get(8)?,
                family: r.get(9)?,
                summary: r.get(10)?,
                license: r.get(11)?,
                platforms_json: r.get(12)?,
                formats_json: r.get(13)?,
                packages_json: r.get(14)?,
                upstream_status: r.get(15)?,
                trust_source: r.get(16)?,
                badges_json: r.get(17)?,
                tags_json: r.get(18)?,
                source_adapter: r.get(19)?,
                release_ts: r.get(20)?,
                min_vram_gb: r.get(21)?,
                vetting_status: r.get(22)?,
                likes: r.get(23)?,
                hf_likes: r.get(24)?,
                trending_score: r.get(25)?,
                seeders: r.get(26)?,
            })
        })?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }

        let needle = query.map(str::trim).unwrap_or("").to_lowercase();
        if needle.is_empty() {
            return Ok(items
                .into_iter()
                .map(|item| CatalogSearchHit {
                    item,
                    match_tier: None,
                    match_reason: None,
                })
                .collect());
        }

        // Variant labels / file names, grouped by item (quant variants are secondary fields).
        let mut variant_terms: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        {
            let mut vstmt = conn.prepare("SELECT item_id, quant_label, files_json FROM variants")?;
            let vrows = vstmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in vrows {
                let (item_id, quant, files_json) = row?;
                let entry = variant_terms.entry(item_id).or_default();
                if !quant.trim().is_empty() {
                    entry.push(quant);
                }
                for f in json_string_list(&files_json) {
                    entry.push(f);
                }
                if let Ok(serde_json::Value::Array(files)) =
                    serde_json::from_str::<serde_json::Value>(&files_json)
                {
                    for f in files {
                        if let Some(name) = f.get("name").and_then(|n| n.as_str()) {
                            entry.push(name.to_string());
                        }
                    }
                }
            }
        }

        let mut hits: Vec<CatalogSearchHit> = Vec::new();
        for item in items {
            let variants = variant_terms
                .get(&item.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if let Some((tier, reason)) = classify_search_match(&item, variants, &needle) {
                hits.push(CatalogSearchHit {
                    item,
                    match_tier: Some(tier),
                    match_reason: reason,
                });
            }
        }
        // Stable sort keeps release_ts DESC, name ASC inside each tier.
        hits.sort_by_key(|h| h.match_tier.unwrap_or(0));
        Ok(hits)
    }

    pub fn inspect_item(&self, item_id: &str) -> Result<InspectView> {
        // Transfers and Agent Queue rows reference variant ids; resolve those to the parent item.
        let resolved: Option<String> = {
            let conn = self.conn.lock().expect("db lock poisoned");
            let direct: Option<String> = conn
                .query_row(
                    "SELECT id FROM catalog_items WHERE id = ?1 OR slug = ?1",
                    params![item_id],
                    |r| r.get(0),
                )
                .optional()?;
            match direct {
                Some(d) => Some(d),
                None => conn
                    .query_row("SELECT item_id FROM variants WHERE id = ?1", params![item_id], |r| r.get(0))
                    .optional()?,
            }
        };
        let item_id: &str = resolved.as_deref().unwrap_or(item_id);
        let conn = self.conn.lock().expect("db lock poisoned");
        let item = conn
            .query_row(
                "SELECT id, item_type, slug, org, name, category, repo_id, version, revision,
                        family, summary, license, platforms_json, formats_json, packages_json,
                        upstream_status, trust_source, badges_json, tags_json, source_adapter,
                        release_ts, min_vram_gb, vetting_status,
                        likes, hf_likes, trending_score, seeders
                 FROM catalog_items WHERE id = ?1 OR slug = ?1",
                params![item_id],
                |r| {
                    Ok(CatalogItem {
                        id: r.get(0)?,
                        item_type: r.get(1)?,
                        slug: r.get(2)?,
                        org: r.get(3)?,
                        name: r.get(4)?,
                        category: r.get(5)?,
                        repo_id: r.get(6)?,
                        version: r.get(7)?,
                        revision: r.get(8)?,
                        family: r.get(9)?,
                        summary: r.get(10)?,
                        license: r.get(11)?,
                        platforms_json: r.get(12)?,
                        formats_json: r.get(13)?,
                        packages_json: r.get(14)?,
                        upstream_status: r.get(15)?,
                        trust_source: r.get(16)?,
                        badges_json: r.get(17)?,
                        tags_json: r.get(18)?,
                        source_adapter: r.get(19)?,
                        release_ts: r.get(20)?,
                        min_vram_gb: r.get(21)?,
                        vetting_status: r.get(22)?,
                        likes: r.get(23)?,
                        hf_likes: r.get(24)?,
                        trending_score: r.get(25)?,
                        seeders: r.get(26)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| OmogError::NotFound(format!("catalog item '{item_id}'")))?;

        let mut stmt = conn.prepare(
            "SELECT id, item_id, infohash_v1, infohash_v2, quant_label, files_json, size_bytes,
                    est_vram_gb, est_kv_gb_per_8k, magnet_uri, magnet_v2_only, seeds, leechers,
                    has_pickle, terms_gated, terms_accepted_at, trust_source, packing_version,
                    webseeds_json, badges_json, trust_json
             FROM variants WHERE item_id = ?1
             ORDER BY CASE WHEN id LIKE 'ms-%' AND infohash_v1 IS NULL AND infohash_v2 IS NULL
                           AND magnet_uri LIKE 'https://modelscope.cn/%' THEN 1 ELSE 0 END,
                      size_bytes ASC",
        )?;
        let vrows = stmt.query_map(params![item.id], |r| {
            Ok(VariantRecord {
                id: r.get(0)?,
                item_id: r.get(1)?,
                infohash_v1: r.get(2)?,
                infohash_v2: r.get(3)?,
                quant_label: r.get(4)?,
                files_json: r.get(5)?,
                size_bytes: r.get::<_, i64>(6)? as u64,
                est_vram_gb: r.get(7)?,
                est_kv_gb_per_8k: r.get(8)?,
                magnet_uri: r.get(9)?,
                magnet_v2_only: r.get::<_, i32>(10)? != 0,
                seeds: r.get(11)?,
                leechers: r.get(12)?,
                has_pickle: r.get::<_, i32>(13)? != 0,
                terms_gated: r.get::<_, i32>(14)? != 0,
                terms_accepted_at: r.get(15)?,
                trust_source: r.get(16)?,
                packing_version: r.get(17)?,
                webseeds_json: r.get(18)?,
                badges_json: r.get(19)?,
                trust_json: r.get(20)?,
            })
        })?;
        let mut variants = Vec::new();
        for vr in vrows {
            variants.push(vr?);
        }

        // Attach quarantine report if any transfer for this item's variants is quarantined
        let mut q_rep: Option<QuarantineReport> = None;
        for v in &variants {
            let found = conn
                .query_row(
                    "SELECT qr.transfer_id, qr.failing_file, qr.check_name, qr.severity, qr.reason,
                            qr.remediation_steps_json, qr.quarantined_at
                     FROM quarantine_reports qr
                     JOIN transfers t ON t.id = qr.transfer_id
                     WHERE t.variant_id = ?1 LIMIT 1",
                    params![v.id],
                    |r| {
                        let steps_json: String = r.get(5)?;
                        let steps: Vec<String> = serde_json::from_str(&steps_json).unwrap_or_default();
                        Ok(QuarantineReport {
                            transfer_id: r.get(0)?,
                            failing_file: r.get(1)?,
                            check_name: r.get(2)?,
                            severity: r.get(3)?,
                            reason: r.get(4)?,
                            remediation_steps: steps,
                            quarantined_at: r.get(6)?,
                        })
                    },
                )
                .optional()?;
            if found.is_some() {
                q_rep = found;
                break;
            }
        }

        Ok(InspectView {
            item,
            variants,
            quarantine_report: q_rep,
        })
    }

    pub fn upsert_transfer(&self, t: &TransferRecord) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            r#"
            INSERT INTO transfers (
                id, variant_id, stage, target_tier, progress_bytes, total_bytes,
                uploaded_bytes_total, ratio, seed_rule_id, vetting_status, updated_ts,
                engine_id, staging_path, download_speed_bps, upload_speed_bps, peers, error_msg
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
            ON CONFLICT(id) DO UPDATE SET
                stage = excluded.stage,
                target_tier = excluded.target_tier,
                progress_bytes = excluded.progress_bytes,
                total_bytes = excluded.total_bytes,
                uploaded_bytes_total = excluded.uploaded_bytes_total,
                ratio = excluded.ratio,
                seed_rule_id = excluded.seed_rule_id,
                vetting_status = excluded.vetting_status,
                updated_ts = excluded.updated_ts,
                engine_id = COALESCE(excluded.engine_id, transfers.engine_id),
                staging_path = COALESCE(excluded.staging_path, transfers.staging_path),
                download_speed_bps = excluded.download_speed_bps,
                upload_speed_bps = excluded.upload_speed_bps,
                peers = excluded.peers,
                error_msg = excluded.error_msg
            "#,
            params![
                t.id,
                t.variant_id,
                t.stage,
                t.target_tier,
                t.progress_bytes as i64,
                t.total_bytes as i64,
                t.uploaded_bytes_total as i64,
                t.ratio,
                t.seed_rule_id,
                t.vetting_status,
                t.updated_ts,
                t.engine_id,
                t.staging_path,
                t.download_speed_bps as i64,
                t.upload_speed_bps as i64,
                t.peers as i64,
                t.error_msg,
            ],
        )?;
        Ok(())
    }

    pub fn get_transfer(&self, id: &str) -> Result<TransferRecord> {
        let all = self.list_transfers()?;
        all.into_iter()
            .find(|t| t.id == id)
            .ok_or_else(|| OmogError::NotFound(format!("transfer '{id}'")))
    }

    pub fn delete_transfer(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let n = conn.execute("DELETE FROM transfers WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    pub fn get_variant(&self, variant_id: &str) -> Result<(CatalogItem, VariantRecord)> {
        let item_id: String = {
            let conn = self.conn.lock().expect("db lock poisoned");
            conn.query_row(
                "SELECT item_id FROM variants WHERE id = ?1",
                params![variant_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| OmogError::NotFound(format!("variant '{variant_id}'")))?
        };
        let view = self.inspect_item(&item_id)?;
        let variant = view
            .variants
            .into_iter()
            .find(|v| v.id == variant_id)
            .ok_or_else(|| OmogError::NotFound(format!("variant '{variant_id}'")))?;
        Ok((view.item, variant))
    }

    pub fn list_transfers(&self) -> Result<Vec<TransferRecord>> {
        self.list_transfers_filtered(None)
    }

    pub fn list_transfers_filtered(&self, vetting_filter: Option<&str>) -> Result<Vec<TransferRecord>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut sql = String::from(
            "SELECT t.id, t.variant_id, t.stage, t.target_tier, t.progress_bytes, t.total_bytes,
                    t.uploaded_bytes_total, t.ratio, t.seed_rule_id, t.vetting_status, t.updated_ts,
                    qr.failing_file, qr.check_name, qr.severity, qr.reason, qr.remediation_steps_json, qr.quarantined_at,
                    t.engine_id, t.staging_path, t.download_speed_bps, t.upload_speed_bps, t.peers, t.error_msg
             FROM transfers t
             LEFT JOIN quarantine_reports qr ON qr.transfer_id = t.id
             WHERE 1=1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(vf) = vetting_filter
            && vf != "all"
            && !vf.is_empty()
        {
            if vf == "vetted" {
                // Never hide quarantined transfers from the default vetted Traffic/Swarm view.
                sql.push_str(" AND (t.vetting_status = ? OR t.stage = 'quarantined' OR t.vetting_status = 'quarantined')");
            } else {
                sql.push_str(" AND t.vetting_status = ?");
            }
            binds.push(vf.to_string());
        }
        sql.push_str(" ORDER BY t.updated_ts DESC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| {
            let tid: String = r.get(0)?;
            let failing_file: Option<String> = r.get(11)?;
            let quarantine_report = if let Some(ff) = failing_file {
                let steps_json: String = r.get::<_, Option<String>>(15)?.unwrap_or_else(|| "[]".into());
                let steps: Vec<String> = serde_json::from_str(&steps_json).unwrap_or_default();
                Some(QuarantineReport {
                    transfer_id: tid.clone(),
                    failing_file: ff,
                    check_name: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                    severity: r.get::<_, Option<String>>(13)?.unwrap_or_else(|| "critical".into()),
                    reason: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
                    remediation_steps: steps,
                    quarantined_at: r.get::<_, Option<String>>(16)?.unwrap_or_default(),
                })
            } else {
                None
            };
            Ok(TransferRecord {
                id: tid,
                variant_id: r.get(1)?,
                stage: r.get(2)?,
                target_tier: r.get(3)?,
                progress_bytes: r.get::<_, i64>(4)? as u64,
                total_bytes: r.get::<_, i64>(5)? as u64,
                uploaded_bytes_total: r.get::<_, i64>(6)? as u64,
                ratio: r.get(7)?,
                seed_rule_id: r.get(8)?,
                vetting_status: r.get(9)?,
                updated_ts: r.get(10)?,
                engine_id: r.get(17)?,
                staging_path: r.get(18)?,
                download_speed_bps: r.get::<_, Option<i64>>(19)?.unwrap_or(0) as u64,
                upload_speed_bps: r.get::<_, Option<i64>>(20)?.unwrap_or(0) as u64,
                peers: r.get::<_, Option<i64>>(21)?.unwrap_or(0) as u32,
                error_msg: r.get(22)?,
                quarantine_report,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_quarantine_report(&self, qr: &QuarantineReport) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let steps_json = serde_json::to_string(&qr.remediation_steps)?;
        conn.execute(
            r#"
            INSERT INTO quarantine_reports (
                transfer_id, failing_file, check_name, severity, reason, remediation_steps_json, quarantined_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(transfer_id) DO UPDATE SET
                failing_file = excluded.failing_file,
                check_name = excluded.check_name,
                severity = excluded.severity,
                reason = excluded.reason,
                remediation_steps_json = excluded.remediation_steps_json,
                quarantined_at = excluded.quarantined_at
            "#,
            params![
                qr.transfer_id,
                qr.failing_file,
                qr.check_name,
                qr.severity,
                qr.reason,
                steps_json,
                qr.quarantined_at,
            ],
        )?;
        Ok(())
    }

    pub fn get_quarantine_report(&self, transfer_id: &str) -> Result<QuarantineReport> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.query_row(
            "SELECT transfer_id, failing_file, check_name, severity, reason, remediation_steps_json, quarantined_at
             FROM quarantine_reports WHERE transfer_id = ?1",
            params![transfer_id],
            |r| {
                let steps_json: String = r.get(5)?;
                let steps: Vec<String> = serde_json::from_str(&steps_json).unwrap_or_default();
                Ok(QuarantineReport {
                    transfer_id: r.get(0)?,
                    failing_file: r.get(1)?,
                    check_name: r.get(2)?,
                    severity: r.get(3)?,
                    reason: r.get(4)?,
                    remediation_steps: steps,
                    quarantined_at: r.get(6)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| OmogError::NotFound(format!("quarantine report '{transfer_id}'")))
    }

    pub fn list_quarantine_reports(&self) -> Result<Vec<QuarantineReport>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT transfer_id, failing_file, check_name, severity, reason, remediation_steps_json, quarantined_at
             FROM quarantine_reports ORDER BY quarantined_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let steps_json: String = r.get(5)?;
            let steps: Vec<String> = serde_json::from_str(&steps_json).unwrap_or_default();
            Ok(QuarantineReport {
                transfer_id: r.get(0)?,
                failing_file: r.get(1)?,
                check_name: r.get(2)?,
                severity: r.get(3)?,
                reason: r.get(4)?,
                remediation_steps: steps,
                quarantined_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_quarantine_report(&self, transfer_id: &str) -> Result<bool> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let n = conn.execute(
            "DELETE FROM quarantine_reports WHERE transfer_id = ?1",
            params![transfer_id],
        )?;
        let _ = conn.execute("DELETE FROM transfers WHERE id = ?1 AND stage = 'quarantined'", params![transfer_id]);
        Ok(n > 0)
    }

    pub fn list_seed_rules(&self) -> Result<Vec<SeedRule>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, name, rare_seed_threshold, max_ratio, nvme_quota_gb, enabled FROM seed_rules ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SeedRule {
                id: r.get(0)?,
                name: r.get(1)?,
                rare_seed_threshold: r.get(2)?,
                max_ratio: r.get(3)?,
                nvme_quota_gb: r.get::<_, i64>(4)? as u64,
                enabled: r.get::<_, i32>(5)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_seed_rule(&self, rule: &SeedRule) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            r#"
            INSERT INTO seed_rules (id, name, rare_seed_threshold, max_ratio, nvme_quota_gb, enabled)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                rare_seed_threshold = excluded.rare_seed_threshold,
                max_ratio = excluded.max_ratio,
                nvme_quota_gb = excluded.nvme_quota_gb,
                enabled = excluded.enabled
            "#,
            params![
                rule.id,
                rule.name,
                rule.rare_seed_threshold,
                rule.max_ratio,
                rule.nvme_quota_gb as i64,
                rule.enabled as i32,
            ],
        )?;
        Ok(())
    }

    pub fn stage_queue_request(
        &self,
        agent_id: &str,
        variant_id: &str,
        reason: &str,
        rig_vram_gb: f32,
        auto_approve: bool,
    ) -> Result<AgentQueueItem> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let (est_vram, seeds, has_pickle, terms_gated, terms_accepted_at, trust_source): (
            f32,
            u32,
            bool,
            bool,
            Option<String>,
            String,
        ) = conn
            .query_row(
                "SELECT est_vram_gb, seeds, has_pickle, terms_gated, terms_accepted_at, trust_source FROM variants WHERE id = ?1",
                params![variant_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, i32>(2)? != 0,
                        r.get::<_, i32>(3)? != 0,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| OmogError::NotFound(format!("variant '{variant_id}'")))?;

        let fits_rig = est_vram <= rig_vram_gb;
        let peer_health = if seeds == 0 {
            "0 seeds (endangered)".into()
        } else if seeds < 5 {
            format!("{seeds} seeds (endangered)")
        } else {
            format!("{seeds} seeds (healthy)")
        };

        // Safety invariant: terms_gated and has_pickle items NEVER auto-approve!
        let status = if auto_approve && !terms_gated && !has_pickle && fits_rig {
            "auto_approved".to_string()
        } else {
            "pending".to_string()
        };

        let item = AgentQueueItem {
            req_id: format!("req-{}", &Uuid::new_v4().to_string()[..8]),
            agent_id: agent_id.to_string(),
            reason: reason.to_string(),
            variant_id: variant_id.to_string(),
            fits_rig,
            peer_health,
            trust_level: trust_source,
            terms_gated,
            terms_accepted_at,
            has_pickle,
            status,
            created_ts: Utc::now().to_rfc3339(),
            auto_approved: false,
            approved_by: String::new(),
            decision_note: String::new(),
            yolo_requested: false,
        };

        conn.execute(
            r#"
            INSERT INTO agent_queue (
                req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level,
                terms_gated, terms_accepted_at, has_pickle, status, created_ts, approved_by
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            "#,
            params![
                item.req_id,
                item.agent_id,
                item.reason,
                item.variant_id,
                item.fits_rig as i32,
                item.peer_health,
                item.trust_level,
                item.terms_gated as i32,
                item.terms_accepted_at,
                item.has_pickle as i32,
                item.status,
                item.created_ts,
                if item.status == "auto_approved" { "cli_auto_approve" } else { "" },
            ],
        )?;
        Ok(item)
    }

    pub fn get_queue_item(&self, req_id: &str) -> Result<AgentQueueItem> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.query_row(
            &format!("SELECT {QUEUE_COLS} FROM agent_queue WHERE req_id = ?1"),
            params![req_id],
            queue_item_from_row,
        )
        .optional()?
        .ok_or_else(|| OmogError::NotFound(format!("queue request '{req_id}'")))
    }

    /// Marks a freshly staged request so the daemon auto-approves it (YOLO Mode was ON).
    pub fn mark_queue_yolo_requested(&self, req_id: &str) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "UPDATE agent_queue SET yolo_requested = 1 WHERE req_id = ?1 AND status = 'pending'",
            params![req_id],
        )?;
        Ok(())
    }

    /// Pending requests staged by stdio MCP / CLI / TUI while YOLO Mode was ON.
    pub fn list_yolo_requested_pending(&self) -> Result<Vec<AgentQueueItem>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(&format!(
            "SELECT {QUEUE_COLS} FROM agent_queue WHERE status = 'pending' AND yolo_requested = 1 ORDER BY created_ts ASC"
        ))?;
        let rows = stmt.query_map([], queue_item_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Drops stale YOLO pickup flags (used when YOLO Mode is turned OFF, so re-enabling it later
    /// never auto-approves requests that were waiting in between).
    pub fn clear_yolo_requested(&self) -> Result<usize> {
        let conn = self.conn.lock().expect("db lock poisoned");
        Ok(conn.execute("UPDATE agent_queue SET yolo_requested = 0 WHERE yolo_requested = 1", [])?)
    }

    /// Records the YOLO decision. Status is "auto_approved" on success or stays "pending".
    pub fn set_queue_yolo_decision(
        &self,
        req_id: &str,
        status: &str,
        approved_by: &str,
        note: &str,
    ) -> Result<AgentQueueItem> {
        {
            let conn = self.conn.lock().expect("db lock poisoned");
            let updated = conn.execute(
                "UPDATE agent_queue SET status = ?2, approved_by = ?3, decision_note = ?4, yolo_requested = 0 WHERE req_id = ?1",
                params![req_id, status, approved_by, note],
            )?;
            if updated == 0 {
                return Err(OmogError::NotFound(format!("queue request '{req_id}'")));
            }
        }
        self.get_queue_item(req_id)
    }

    pub fn list_queue(&self) -> Result<Vec<AgentQueueItem>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(&format!(
            "SELECT {QUEUE_COLS} FROM agent_queue ORDER BY created_ts DESC"
        ))?;
        let rows = stmt.query_map([], queue_item_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn set_queue_status(&self, req_id: &str, new_status: &str) -> Result<AgentQueueItem> {
        {
            let conn = self.conn.lock().expect("db lock poisoned");
            let by = if new_status == "approved" { "user" } else { "" };
            let updated = conn.execute(
                "UPDATE agent_queue SET status = ?2, approved_by = ?3, yolo_requested = 0 WHERE req_id = ?1",
                params![req_id, new_status, by],
            )?;
            if updated == 0 {
                return Err(OmogError::NotFound(format!("queue request '{req_id}'")));
            }
        }
        self.get_queue_item(req_id)
    }

    pub fn upsert_library_entry(&self, entry: &LibraryEntry) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let legacy_type = if entry.item_type == "tool" { "tool" } else { "weight" };
        conn.execute(
            r#"
            INSERT INTO library_entries (
                id, asset_type, item_type, category, dest_path, verified_sha256,
                header_check, vetting_status, ready_for_json, seeding_active, added_ts,
                size_bytes, torrent_path, magnet_uri
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
            ON CONFLICT(id) DO UPDATE SET
                item_type = excluded.item_type,
                category = excluded.category,
                dest_path = excluded.dest_path,
                verified_sha256 = excluded.verified_sha256,
                header_check = excluded.header_check,
                vetting_status = excluded.vetting_status,
                ready_for_json = excluded.ready_for_json,
                seeding_active = excluded.seeding_active,
                size_bytes = CASE WHEN excluded.size_bytes > 0 THEN excluded.size_bytes ELSE library_entries.size_bytes END,
                torrent_path = COALESCE(excluded.torrent_path, library_entries.torrent_path),
                magnet_uri = COALESCE(excluded.magnet_uri, library_entries.magnet_uri)
            "#,
            params![
                entry.id,
                legacy_type,
                entry.item_type,
                entry.category,
                entry.dest_path,
                entry.verified_sha256,
                entry.header_check,
                entry.vetting_status,
                entry.ready_for_json,
                entry.seeding_active as i32,
                entry.added_ts,
                entry.size_bytes as i64,
                entry.torrent_path,
                entry.magnet_uri,
            ],
        )?;
        Ok(())
    }

    pub fn list_library(&self, item_type: Option<&str>) -> Result<Vec<LibraryEntry>> {
        self.list_library_filtered(item_type, None)
    }

    pub fn list_library_filtered(
        &self,
        item_type: Option<&str>,
        vetting_filter: Option<&str>,
    ) -> Result<Vec<LibraryEntry>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut sql = String::from(
            "SELECT l.id, l.item_type, l.category, l.dest_path, l.verified_sha256, l.header_check,
                    l.vetting_status, l.ready_for_json, l.seeding_active, l.added_ts,
                    qr.failing_file, qr.check_name, qr.severity, qr.reason, qr.remediation_steps_json, qr.quarantined_at,
                    l.size_bytes, l.torrent_path, l.magnet_uri
             FROM library_entries l
             LEFT JOIN quarantine_reports qr ON qr.transfer_id = l.id
             WHERE 1=1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(t) = item_type {
            let norm = match t {
                "weight" => "model",
                other => other,
            };
            if norm != "all" && !norm.is_empty() {
                sql.push_str(" AND l.item_type = ?");
                binds.push(norm.to_string());
            }
        }
        if let Some(vf) = vetting_filter
            && vf != "all"
            && !vf.is_empty()
        {
            sql.push_str(" AND l.vetting_status = ?");
            binds.push(vf.to_string());
        }
        sql.push_str(" ORDER BY l.added_ts DESC");

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| {
            let id: String = r.get(0)?;
            let failing_file: Option<String> = r.get(10)?;
            let quarantine_report = if let Some(ff) = failing_file {
                let steps_json: String = r.get::<_, Option<String>>(14)?.unwrap_or_else(|| "[]".into());
                let steps: Vec<String> = serde_json::from_str(&steps_json).unwrap_or_default();
                Some(QuarantineReport {
                    transfer_id: id.clone(),
                    failing_file: ff,
                    check_name: r.get::<_, Option<String>>(11)?.unwrap_or_default(),
                    severity: r.get::<_, Option<String>>(12)?.unwrap_or_else(|| "critical".into()),
                    reason: r.get::<_, Option<String>>(13)?.unwrap_or_default(),
                    remediation_steps: steps,
                    quarantined_at: r.get::<_, Option<String>>(15)?.unwrap_or_default(),
                })
            } else {
                None
            };
            Ok(LibraryEntry {
                id,
                item_type: r.get(1)?,
                category: r.get(2)?,
                dest_path: r.get(3)?,
                verified_sha256: r.get(4)?,
                header_check: r.get(5)?,
                vetting_status: r.get(6)?,
                ready_for_json: r.get(7)?,
                seeding_active: r.get::<_, i32>(8)? != 0,
                added_ts: r.get(9)?,
                size_bytes: r.get::<_, Option<i64>>(16)?.unwrap_or(0) as u64,
                torrent_path: r.get(17)?,
                magnet_uri: r.get(18)?,
                quarantine_report,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewsFeedStatusRow {
    pub feed_id: String,
    pub fetched_ts: String,
    pub last_status: String,
    pub last_error: Option<String>,
    pub last_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NewsItem {
    pub id: String,
    /// "models" | "tools" | "datasets" | "policy"
    pub kind: String,
    pub source: String,
    pub title: String,
    pub url: String,
    pub summary: String,
    pub published_ts: String,
    pub is_breaking: bool,
    pub read_at: Option<String>,
    pub fetched_ts: String,
}

/// Max newest stories kept per feed source when browsing News without a search query.
pub const NEWS_BROWSE_PER_SOURCE_CAP: usize = 15;

#[derive(Debug, Clone, Default)]
pub struct NewsQuery {
    pub q: Option<String>,
    /// Allowed kinds (already policy-filtered by the caller).
    pub kinds: Vec<String>,
    pub limit: usize,
    pub breaking_only: bool,
    /// Optional single feed source (the feed display name stored in `news_items.source`).
    /// When set (non-blank), only that source's stories are returned and the
    /// per-source browse cap is bypassed, so drilling into one feed shows its
    /// full recent stream up to `limit`.
    pub source: Option<String>,
}

impl Database {
    pub fn upsert_news_item(&self, item: &NewsItem) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        // Read-state carry-over: if this story arrives under a new id (e.g. the same
        // article URL re-categorised into another feed kind, since ids hash kind+url),
        // inherit read_at from an existing row with the same URL so a refresh never
        // turns an already-read story back into "unread".
        let mut item = item.clone();
        if item.read_at.is_none() && !item.url.trim().is_empty() {
            let exists: bool = conn
                .query_row("SELECT 1 FROM news_items WHERE id = ?1", params![item.id], |_| Ok(()))
                .is_ok();
            if !exists {
                item.read_at = conn
                    .query_row(
                        "SELECT read_at FROM news_items WHERE url = ?1 AND read_at IS NOT NULL ORDER BY read_at ASC LIMIT 1",
                        params![item.url],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .ok()
                    .flatten();
            }
        }
        conn.execute(
            r#"
            INSERT INTO news_items (id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                source = excluded.source,
                title = excluded.title,
                url = excluded.url,
                summary = excluded.summary,
                published_ts = excluded.published_ts,
                is_breaking = excluded.is_breaking,
                fetched_ts = excluded.fetched_ts
            "#,
            params![
                item.id,
                item.kind,
                item.source,
                item.title,
                item.url,
                item.summary,
                item.published_ts,
                item.is_breaking as i32,
                item.read_at,
                item.fetched_ts,
            ],
        )?;
        Ok(())
    }

    fn news_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<NewsItem> {
        let mut item = NewsItem {
            id: r.get(0)?,
            kind: r.get(1)?,
            source: r.get(2)?,
            title: r.get(3)?,
            url: r.get(4)?,
            summary: r.get(5)?,
            published_ts: r.get(6)?,
            is_breaking: r.get::<_, i32>(7)? != 0,
            read_at: r.get(8)?,
            fetched_ts: r.get(9)?,
        };
        // On-read normalization: rows saved before human-readable link handling
        // (e.g. OpenFace API manifest JSON links) are shown with a readable page
        // and summary without rewriting the stored database.
        crate::news::normalize_news_item(&mut item);
        Ok(item)
    }

    /// News stories for the News view (Web UI `/v1/news` and the TUI News tab).
    ///
    /// Browsing without a search query keeps at most [`NEWS_BROWSE_PER_SOURCE_CAP`]
    /// newest stories per feed source, so a high-volume feed (e.g. NostrFace)
    /// cannot bury the other feeds in the same category. A non-empty search query
    /// searches every stored story with no per-source cap. The result is always
    /// newest first (`published_ts DESC, fetched_ts DESC`) and limited to
    /// `query.limit` (default 100, max 500).
    pub fn list_news(&self, query: &NewsQuery) -> Result<Vec<NewsItem>> {
        self.list_news_with_cap(query, true)
    }

    /// Every matching stored story, newest first, with no per-source browse cap.
    /// Used for internal counts (e.g. the TUI "News refreshed · N new" message).
    pub fn list_news_uncapped(&self, query: &NewsQuery) -> Result<Vec<NewsItem>> {
        self.list_news_with_cap(query, false)
    }

    fn list_news_with_cap(&self, query: &NewsQuery, browse_cap: bool) -> Result<Vec<NewsItem>> {
        if query.kinds.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().expect("db lock poisoned");
        let placeholders = vec!["?"; query.kinds.len()].join(", ");
        let mut sql = format!(
            "SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts
             FROM news_items WHERE kind IN ({placeholders})"
        );
        let mut binds: Vec<String> = query.kinds.clone();
        if let Some(q) = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            sql.push_str(" AND (title LIKE ? ESCAPE '\\' OR summary LIKE ? ESCAPE '\\' OR source LIKE ? ESCAPE '\\')");
            let esc = q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let pat = format!("%{esc}%");
            binds.push(pat.clone());
            binds.push(pat.clone());
            binds.push(pat);
        }
        if query.breaking_only {
            sql.push_str(" AND is_breaking = 1");
        }
        // Single-source drill-down: filter in SQL (before LIMIT) so newer stories
        // from other feeds can never starve the selected feed's page.
        let source = query.source.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(src) = source {
            sql.push_str(" AND source = ?");
            binds.push(src.to_string());
        }
        let searching = query.q.as_deref().map(str::trim).is_some_and(|q| !q.is_empty());
        if browse_cap && !searching && source.is_none() {
            // Per-source cap while browsing: rank each source's stories newest
            // first and keep only the top NEWS_BROWSE_PER_SOURCE_CAP of each.
            // `source` holds the feed's display name, which is unique per feed.
            sql = format!(
                "WITH matched AS ({sql}), ranked AS (
                   SELECT matched.*, ROW_NUMBER() OVER (
                     PARTITION BY source ORDER BY published_ts DESC, fetched_ts DESC, id ASC
                   ) AS source_rank FROM matched
                 )
                 SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts
                 FROM ranked WHERE source_rank <= {NEWS_BROWSE_PER_SOURCE_CAP}"
            );
        }
        sql.push_str(" ORDER BY published_ts DESC, fetched_ts DESC LIMIT ?");
        let limit = if query.limit == 0 { 100 } else { query.limit.min(500) };
        let mut stmt = conn.prepare(&sql)?;
        let mut params_vec: Vec<rusqlite::types::Value> = binds
            .into_iter()
            .map(rusqlite::types::Value::Text)
            .collect();
        params_vec.push(rusqlite::types::Value::Integer(limit as i64));
        let rows = stmt.query_map(rusqlite::params_from_iter(params_vec.iter()), Self::news_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Dashboard ticker selection: the newest per_kind stories from each allowed
    /// kind, in the order the kinds are given (Models, Tools, Datasets, then Policy
    /// when opted in). Kinds with fewer than per_kind stories contribute what they
    /// have, so the ticker length is at most per_kind * kinds.len() (6, or 8 with
    /// Policy) and [1/N] always matches the real length. Within a kind: newest first.
    pub fn news_ticker_balanced(&self, kinds: &[String], per_kind: usize) -> Result<Vec<NewsItem>> {
        let mut out = Vec::new();
        if per_kind == 0 {
            return Ok(out);
        }
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts
             FROM news_items WHERE kind = ?1
             ORDER BY published_ts DESC, fetched_ts DESC, id ASC LIMIT ?2",
        )?;
        let mut seen: Vec<&String> = Vec::new();
        for kind in kinds {
            if seen.contains(&kind) {
                continue;
            }
            seen.push(kind);
            let rows = stmt.query_map(params![kind, per_kind as i64], Self::news_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    /// Dashboard ticker (DBS-72): the newest story from each source, newest first,
    /// across the allowed kinds (Policy only when opted in). Reading the same live
    /// news_items table and newest-first order as the News tab means the ticker's
    /// first headline is the newest story the News tab lists, while taking at most
    /// one story per source keeps a noisy feed from filling the ticker.
    /// At most limit stories.
    pub fn news_ticker_newest_per_source(&self, kinds: &[String], limit: usize) -> Result<Vec<NewsItem>> {
        if kinds.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().expect("db lock poisoned");
        let placeholders = (1..=kinds.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ");
        let sql = format!(
            "WITH matched AS (
               SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts
               FROM news_items WHERE kind IN ({placeholders})
             ), ranked AS (
               SELECT matched.*, ROW_NUMBER() OVER (
                 PARTITION BY source ORDER BY published_ts DESC, fetched_ts DESC, id ASC
               ) AS source_rank FROM matched
             )
             SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts
             FROM ranked WHERE source_rank = 1
             ORDER BY published_ts DESC, fetched_ts DESC, id ASC LIMIT ?{}",
            kinds.len() + 1
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut params_vec: Vec<rusqlite::types::Value> =
            kinds.iter().map(|k| rusqlite::types::Value::Text(k.clone())).collect();
        params_vec.push(rusqlite::types::Value::Integer(limit as i64));
        let rows = stmt.query_map(rusqlite::params_from_iter(params_vec.iter()), Self::news_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Number of stored news stories (all kinds). Used to decide whether a fresh
    /// install should get an early background news refresh.
    pub fn news_item_count(&self) -> Result<usize> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM news_items", [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// Top N ticker items: breaking first, then most recent, restricted to allowed kinds.
    pub fn news_ticker(&self, kinds: &[String], limit: usize) -> Result<Vec<NewsItem>> {
        if kinds.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().expect("db lock poisoned");
        let placeholders = vec!["?"; kinds.len()].join(", ");
        let sql = format!(
            "SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts
             FROM news_items WHERE kind IN ({placeholders})
             ORDER BY is_breaking DESC, published_ts DESC LIMIT ?1"
        );
        // LIMIT uses ?1; kind placeholders follow.
        let sql = sql.replace(
            &format!("kind IN ({placeholders})"),
            &format!(
                "kind IN ({})",
                (0..kinds.len()).map(|i| format!("?{}", i + 2)).collect::<Vec<_>>().join(", ")
            ),
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut params_vec: Vec<rusqlite::types::Value> = vec![rusqlite::types::Value::Integer(limit as i64)];
        params_vec.extend(kinds.iter().map(|k| rusqlite::types::Value::Text(k.clone())));
        let rows = stmt.query_map(rusqlite::params_from_iter(params_vec.iter()), Self::news_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_news_item(&self, id: &str) -> Result<NewsItem> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.query_row(
            "SELECT id, kind, source, title, url, summary, published_ts, is_breaking, read_at, fetched_ts FROM news_items WHERE id = ?1",
            params![id],
            Self::news_row,
        )
        .optional()?
        .ok_or_else(|| OmogError::NotFound(format!("news item '{id}'")))
    }

    /// Marks a news item read (idempotent: keeps the first read_at).
    pub fn mark_news_read(&self, id: &str) -> Result<NewsItem> {
        {
            let conn = self.conn.lock().expect("db lock poisoned");
            let n = conn.execute(
                "UPDATE news_items SET read_at = COALESCE(read_at, ?2) WHERE id = ?1",
                params![id, Utc::now().to_rfc3339()],
            )?;
            if n == 0 {
                return Err(OmogError::NotFound(format!("news item '{id}'")));
            }
        }
        self.get_news_item(id)
    }

    /// Marks every unread news item as read (persisted in SQLite). Policy items are
    /// left untouched while Policy feeds are opted out, since they are hidden then.
    /// Returns the number of stories that changed from unread to read.
    pub fn mark_all_news_read(&self, include_policy: bool) -> Result<usize> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let now = Utc::now().to_rfc3339();
        let n = if include_policy {
            conn.execute("UPDATE news_items SET read_at = ?1 WHERE read_at IS NULL", params![now])?
        } else {
            conn.execute(
                "UPDATE news_items SET read_at = ?1 WHERE read_at IS NULL AND kind <> 'policy'",
                params![now],
            )?
        };
        Ok(n)
    }

    /// Marks a news item unread (clears read_at) so it shows as unread again after reload.
    pub fn mark_news_unread(&self, id: &str) -> Result<NewsItem> {
        {
            let conn = self.conn.lock().expect("db lock poisoned");
            let n = conn.execute("UPDATE news_items SET read_at = NULL WHERE id = ?1", params![id])?;
            if n == 0 {
                return Err(OmogError::NotFound(format!("news item '{id}'")));
            }
        }
        self.get_news_item(id)
    }

    pub fn get_news_feed_cache(&self, feed_id: &str) -> Result<Option<(Option<String>, Option<String>)>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let row = conn
            .query_row(
                "SELECT etag, last_modified FROM news_feed_cache WHERE feed_id = ?1",
                params![feed_id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// Returns cached (etag, last_modified) only if the cached URL matches the current feed URL.
    /// Prevents stale validators from being replayed when a starter feed upgrades its URL.
    pub fn get_news_feed_cache_for_url(
        &self,
        feed_id: &str,
        url: &str,
    ) -> Result<Option<(Option<String>, Option<String>)>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let row = conn
            .query_row(
                "SELECT etag, last_modified, last_url FROM news_feed_cache WHERE feed_id = ?1",
                params![feed_id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(etag, lm, last_url)| {
            if last_url.as_deref() == Some(url) {
                Some((etag, lm))
            } else {
                None
            }
        }))
    }

    pub fn get_github_tools_cache(&self, key: &str) -> Result<Option<(Option<String>, Option<String>)>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let row = conn
            .query_row(
                "SELECT etag, body FROM github_tools_cache WHERE query_key = ?1",
                params![key],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    pub fn set_github_tools_cache(&self, key: &str, etag: Option<&str>, body: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "INSERT INTO github_tools_cache (query_key, etag, body, fetched_ts) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(query_key) DO UPDATE SET etag = COALESCE(excluded.etag, github_tools_cache.etag),
                body = COALESCE(excluded.body, github_tools_cache.body), fetched_ts = excluded.fetched_ts",
            params![key, etag, body, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn get_kv(&self, k: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let row = conn
            .query_row("SELECT v FROM omog_kv WHERE k = ?1", params![k], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(row)
    }

    pub fn count_catalog_by_adapter(&self, adapter: &str) -> Result<usize> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM catalog_items WHERE source_adapter = ?1",
            params![adapter],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    pub fn set_kv(&self, k: &str, v: &str) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "INSERT INTO omog_kv (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            params![k, v],
        )?;
        Ok(())
    }

    pub fn set_news_feed_cache(&self, feed_id: &str, etag: Option<&str>, last_modified: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "INSERT INTO news_feed_cache (feed_id, etag, last_modified, fetched_ts, last_status, last_error) VALUES (?1, ?2, ?3, ?4, 'ok', NULL)
             ON CONFLICT(feed_id) DO UPDATE SET etag = excluded.etag, last_modified = excluded.last_modified, fetched_ts = excluded.fetched_ts, last_status = 'ok', last_error = NULL",
            params![feed_id, etag, last_modified, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn set_news_feed_cache_for_url(
        &self,
        feed_id: &str,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "INSERT INTO news_feed_cache (feed_id, etag, last_modified, last_url, fetched_ts, last_status, last_error) VALUES (?1, ?2, ?3, ?4, ?5, 'ok', NULL)
             ON CONFLICT(feed_id) DO UPDATE SET etag = excluded.etag, last_modified = excluded.last_modified, last_url = excluded.last_url, fetched_ts = excluded.fetched_ts, last_status = 'ok', last_error = NULL",
            params![feed_id, etag, last_modified, url, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn record_news_feed_status(
        &self,
        feed_id: &str,
        status: &str,
        error: Option<&str>,
        items: usize,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "INSERT INTO news_feed_cache (feed_id, etag, last_modified, fetched_ts, last_status, last_error, last_items)
             VALUES (?1, NULL, NULL, ?2, ?3, ?4, ?5)
             ON CONFLICT(feed_id) DO UPDATE SET
               fetched_ts = excluded.fetched_ts,
               last_status = excluded.last_status,
               last_error = excluded.last_error,
               last_items = excluded.last_items",
            params![feed_id, Utc::now().to_rfc3339(), status, error, items as i64],
        )?;
        Ok(())
    }

    pub fn list_news_feed_statuses(&self) -> Result<std::collections::HashMap<String, NewsFeedStatusRow>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT feed_id, fetched_ts, COALESCE(last_status, 'ok'), last_error, COALESCE(last_items, 0) FROM news_feed_cache",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(NewsFeedStatusRow {
                feed_id: r.get(0)?,
                fetched_ts: r.get(1)?,
                last_status: r.get(2)?,
                last_error: r.get(3)?,
                last_items: r.get::<_, i64>(4)?.max(0) as usize,
            })
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let row = row?;
            out.insert(row.feed_id.clone(), row);
        }
        Ok(out)
    }
}

impl Database {
    pub fn get_library_entry(&self, id: &str) -> Result<LibraryEntry> {
        self.list_library_filtered(None, Some("all"))?
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| OmogError::NotFound(format!("library item '{id}'")))
    }

    pub fn set_library_vetting(&self, id: &str, vetting_status: &str, seeding_active: bool) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let n = conn.execute(
            "UPDATE library_entries SET vetting_status = ?2, seeding_active = ?3 WHERE id = ?1",
            params![id, vetting_status, seeding_active as i32],
        )?;
        if n == 0 {
            return Err(OmogError::NotFound(format!("library item '{id}'")));
        }
        Ok(())
    }

    /// engine_id: Some(id) sets it, None clears it. fingerprint: Some(fp) stores it, None keeps the stored value.
    pub fn set_library_seed_state(&self, id: &str, engine_id: Option<&str>, fingerprint: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "UPDATE library_entries SET seed_engine_id = ?2, seed_fingerprint = COALESCE(?3, seed_fingerprint) WHERE id = ?1",
            params![id, engine_id, fingerprint],
        )?;
        Ok(())
    }

    pub fn get_library_seed_engine_id(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let v = conn
            .query_row("SELECT seed_engine_id FROM library_entries WHERE id = ?1", params![id], |r| r.get::<_, Option<String>>(0))
            .optional()?;
        Ok(v.flatten())
    }

    pub fn set_library_torrent_info(
        &self,
        id: &str,
        torrent_path: Option<&str>,
        magnet_uri: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "UPDATE library_entries SET torrent_path = ?2, magnet_uri = ?3 WHERE id = ?1",
            params![id, torrent_path, magnet_uri],
        )?;
        Ok(())
    }

    pub fn update_library_size(&self, id: &str, size_bytes: u64) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            "UPDATE library_entries SET size_bytes = ?2 WHERE id = ?1",
            params![id, size_bytes as i64],
        )?;
        Ok(())
    }

    pub fn get_library_seed_fingerprint(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let v = conn
            .query_row("SELECT seed_fingerprint FROM library_entries WHERE id = ?1", params![id], |r| r.get::<_, Option<String>>(0))
            .optional()?;
        Ok(v.flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::build_quarantine_report;

    #[test]
    fn give_back_seed_rule_defaults_off() {
        let db = Database::open_in_memory().unwrap();
        let rules = db.list_seed_rules().unwrap();
        let gb = rules.iter().find(|r| r.id == "give-back-endangered").unwrap();
        assert!(!gb.enabled);
        assert_eq!(gb.rare_seed_threshold, 5);
        assert_eq!(gb.max_ratio, 3.0);
        assert_eq!(gb.nvme_quota_gb, 500);
    }

    #[test]
    fn persists_and_joins_quarantine_reports_and_filters_vetted_vs_unvetted() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_transfer(&TransferRecord {
            id: "tx-q1".into(),
            variant_id: "var-1".into(),
            stage: "quarantined".into(),
            target_tier: "nvme_staging".into(),
            progress_bytes: 100,
            total_bytes: 100,
            uploaded_bytes_total: 0,
            ratio: 0.0,
            seed_rule_id: None,
            vetting_status: "quarantined".into(),
            updated_ts: Utc::now().to_rfc3339(),
            engine_id: None,
            staging_path: None,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            peers: 0,
            error_msg: None,
            quarantine_report: None,
        })
        .unwrap();
        db.upsert_transfer(&TransferRecord {
            id: "tx-u1".into(),
            variant_id: "var-2".into(),
            stage: "seeding".into(),
            target_tier: "hdd_library".into(),
            progress_bytes: 200,
            total_bytes: 200,
            uploaded_bytes_total: 50,
            ratio: 0.25,
            seed_rule_id: None,
            vetting_status: "unvetted".into(),
            updated_ts: Utc::now().to_rfc3339(),
            engine_id: None,
            staging_path: None,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            peers: 0,
            error_msg: None,
            quarantine_report: None,
        })
        .unwrap();

        let qr = build_quarantine_report(
            "tx-q1",
            "evil.pkl",
            "pickle_code_exec_scan",
            "critical",
            "malicious pickle opcode detected",
        );
        db.upsert_quarantine_report(&qr).unwrap();

        let all = db.list_transfers_filtered(Some("all")).unwrap();
        assert_eq!(all.len(), 2);
        let q_tx = all.iter().find(|t| t.id == "tx-q1").unwrap();
        assert_eq!(
            q_tx.quarantine_report.as_ref().unwrap().failing_file,
            "evil.pkl"
        );

        let unvetted = db.list_transfers_filtered(Some("unvetted")).unwrap();
        assert_eq!(unvetted.len(), 1);
        assert_eq!(unvetted[0].id, "tx-u1");

        // Quarantined transfers must still appear in the default vetted swarm view.
        let vetted_view = db.list_transfers_filtered(Some("vetted")).unwrap();
        assert!(
            vetted_view.iter().any(|t| t.id == "tx-q1"),
            "quarantined transfer must not be hidden from default vetted view"
        );
    }

    // ---- Search relevance (DBS-28) ---------------------------------------

    fn search_item(id: &str, org: &str, name: &str, release_ts: &str) -> CatalogItem {
        CatalogItem {
            id: id.into(),
            item_type: "model".into(),
            slug: format!("{}-{}", org, name).to_lowercase(),
            org: org.into(),
            name: name.into(),
            category: "llm".into(),
            repo_id: format!("{org}/{name}"),
            version: "main".into(),
            revision: "main".into(),
            family: "gguf".into(),
            summary: "Trending GGUF release on Hugging Face".into(),
            license: "apache-2.0".into(),
            platforms_json: "[]".into(),
            formats_json: "[]".into(),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: "unverified".into(),
            badges_json: "[]".into(),
            tags_json: "[]".into(),
            source_adapter: "huggingface".into(),
            release_ts: release_ts.into(),
            min_vram_gb: 1.0,
            vetting_status: "vetted".into(),
            likes: 0,
            hf_likes: 0,
            trending_score: 0.0,
            seeders: 0,
        }
    }

    /// Mirrors the live catalog: tag-only "unsloth" models are newer than the real
    /// unsloth repos, so plain release_ts ordering used to put them on top.
    fn unsloth_fixture() -> Database {
        let db = Database::open_in_memory().unwrap();
        let mut tag_only = search_item(
            "model:mradermacher/DeepSeek-V4-Pro-Qwen3.5-4B-UNCENSORED-heretic-GGUF",
            "mradermacher",
            "DeepSeek-V4-Pro-Qwen3.5-4B-UNCENSORED-heretic-GGUF",
            "2026-12-20T22:15:47.304116699+00:00",
        );
        tag_only.tags_json = r#"["gguf","unsloth","qwen3_5"]"#.into();
        let mut base_only = search_item(
            "model:SC117/Qwen4-35B-A3B-abliterated-UD-GGUF",
            "SC117",
            "Qwen4-35B-A3B-abliterated-UD-GGUF",
            "2026-12-20T22:15:47.304056820+00:00",
        );
        base_only.tags_json =
            r#"["gguf","base_model:unsloth/Qwen4-35B-A3B-GGUF","base_model:quantized:unsloth/Qwen4-35B-A3B-GGUF"]"#.into();
        let direct = search_item(
            "model:unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF",
            "unsloth",
            "NemoChonk-Nano-95B-A7B-Preview-GGUF",
            "2026-12-20T22:15:47.304038911+00:00",
        );
        let mut summary_only = search_item(
            "model:unsloth/Qwen3-32B-GGUF",
            "unsloth",
            "Qwen3-32B-GGUF",
            "2026-12-19T18:00:00Z",
        );
        summary_only.summary = "Unsloth Dynamic GGUF quantizations of Qwen3-32B".into();
        let mut tool = search_item("tool:unsloth@v0.1.939-beta", "unslothai", "Unsloth", "2026-12-19T09:13:39Z");
        tool.item_type = "tool".into();
        tool.slug = "unsloth".into();
        for it in [&tag_only, &base_only, &direct, &summary_only, &tool] {
            db.upsert_catalog_item(it).unwrap();
        }
        db
    }

    #[test]
    fn search_ranks_direct_identity_matches_above_newer_secondary_matches() {
        let db = unsloth_fixture();
        let hits = db.search_catalog_filtered(Some("all"), Some("Unsloth"), None).unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.item.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "model:unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF",
                "model:unsloth/Qwen3-32B-GGUF",
                "tool:unsloth@v0.1.939-beta",
                "model:mradermacher/DeepSeek-V4-Pro-Qwen3.5-4B-UNCENSORED-heretic-GGUF",
                "model:SC117/Qwen4-35B-A3B-abliterated-UD-GGUF",
            ]
        );
        let tiers: Vec<Option<u8>> = hits.iter().map(|h| h.match_tier).collect();
        assert_eq!(tiers, vec![Some(0), Some(0), Some(0), Some(1), Some(1)]);
        // Direct title/org hits carry no explanation.
        assert!(hits[..3].iter().all(|h| h.match_reason.is_none()));
        assert_eq!(hits[3].match_reason.as_deref(), Some("Matched in tags: unsloth"));
        assert_eq!(
            hits[4].match_reason.as_deref(),
            Some("Matched in base model: unsloth/Qwen4-35B-A3B-GGUF")
        );
        // list_catalog_filtered (CLI / MCP) uses the same ranking.
        let plain: Vec<String> = db
            .list_catalog_filtered(Some("all"), Some("unsloth"), None)
            .unwrap()
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(plain, ids);
    }

    #[test]
    fn search_without_query_keeps_default_order_and_no_match_metadata() {
        let db = unsloth_fixture();
        let hits = db.search_catalog_filtered(None, Some("   "), None).unwrap();
        assert_eq!(hits.len(), 5);
        assert_eq!(hits[0].item.org, "mradermacher");
        assert!(hits.iter().all(|h| h.match_tier.is_none() && h.match_reason.is_none()));
        let json = serde_json::to_value(&hits[0]).unwrap();
        assert!(json.get("match_reason").is_none());
        assert_eq!(json.get("org").unwrap().as_str(), Some("mradermacher"));
    }

    #[test]
    fn search_explains_summary_category_and_variant_matches() {
        let db = Database::open_in_memory().unwrap();
        let mut summ = search_item("model:a/one", "a", "one", "2026-01-03T00:00:00Z");
        summ.summary = "Quantized with zephyrkit".into();
        let mut cat = search_item("model:a/two", "a", "two", "2026-01-02T00:00:00Z");
        cat.category = "zephyrkit-special".into();
        let var = search_item("model:a/three", "a", "three", "2026-01-01T00:00:00Z");
        for it in [&summ, &cat, &var] {
            db.upsert_catalog_item(it).unwrap();
        }
        db.upsert_variant(&VariantRecord {
            id: "var-three".into(),
            item_id: "model:a/three".into(),
            infohash_v1: None,
            infohash_v2: None,
            quant_label: Some("zephyrkit-Q4_K_M".into()),
            files_json: "[]".into(),
            size_bytes: 1,
            est_vram_gb: 1.0,
            est_kv_gb_per_8k: 0.1,
            magnet_uri: String::new(),
            magnet_v2_only: false,
            seeds: 0,
            leechers: 0,
            has_pickle: false,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source: "unverified".into(),
            packing_version: None,
            webseeds_json: "[]".into(),
            badges_json: "[]".into(),
            trust_json: "{}".into(),
        })
        .unwrap();
        let hits = db.search_catalog_filtered(None, Some("zephyrkit"), None).unwrap();
        let reasons: Vec<Option<&str>> = hits.iter().map(|h| h.match_reason.as_deref()).collect();
        assert_eq!(
            reasons,
            vec![
                Some("Matched in summary"),
                Some("Matched in category: zephyrkit-special"),
                Some("Matched in variant: zephyrkit-Q4_K_M"),
            ]
        );
    }

    #[test]
    fn search_ignores_hidden_raw_metadata_and_id_type_prefix() {
        let db = Database::open_in_memory().unwrap();
        let mut noisy = search_item("model:someone/quiet-model", "someone", "quiet-model", "2026-01-01T00:00:00Z");
        // "unsloth" only appears in internal/raw JSON blobs and badge lists that cards never show.
        noisy.badges_json = r#"["unsloth"]"#.into();
        noisy.platforms_json = r#"["unsloth"]"#.into();
        noisy.packages_json = r#"[{"name":"unsloth"}]"#.into();
        // Malformed tags_json must not be substring-matched as raw text.
        noisy.tags_json = "unsloth".into();
        db.upsert_catalog_item(&noisy).unwrap();
        db.upsert_variant(&VariantRecord {
            id: "var-noisy".into(),
            item_id: "model:someone/quiet-model".into(),
            infohash_v1: None,
            infohash_v2: None,
            quant_label: None,
            files_json: "[]".into(),
            size_bytes: 1,
            est_vram_gb: 1.0,
            est_kv_gb_per_8k: 0.1,
            magnet_uri: "magnet:?dn=unsloth".into(),
            magnet_v2_only: false,
            seeds: 0,
            leechers: 0,
            has_pickle: false,
            terms_gated: false,
            terms_accepted_at: None,
            trust_source: "unverified".into(),
            packing_version: None,
            webseeds_json: r#"["https://unsloth.example"]"#.into(),
            badges_json: r#"["unsloth"]"#.into(),
            trust_json: r#"{"note":"unsloth"}"#.into(),
        })
        .unwrap();
        let hits = db.search_catalog_filtered(None, Some("unsloth"), None).unwrap();
        assert!(hits.is_empty(), "hidden metadata produced mystery hits: {hits:?}");

        // The "model:" id prefix is internal, so searching "model" is not a direct hit.
        let hits = db.search_catalog_filtered(None, Some("model"), None).unwrap();
        assert_eq!(hits.len(), 1, "name quiet-model legitimately contains 'model'");
        assert_eq!(hits[0].match_tier, Some(0));
        let mut other = search_item("model:other/thing", "other", "thing", "2026-01-02T00:00:00Z");
        other.slug = "other-thing".into();
        db.upsert_catalog_item(&other).unwrap();
        let ids: Vec<String> = db
            .search_catalog_filtered(None, Some("model"), None)
            .unwrap()
            .into_iter()
            .map(|h| h.item.id)
            .collect();
        assert_eq!(ids, vec!["model:someone/quiet-model".to_string()]);
    }

    // ---- Dashboard ticker: newest 2 stories per enabled kind (DBS-59) ----
    fn ticker_item(db: &Database, id: &str, kind: &str, day: u32) {
        let ts = format!("2026-12-{day:02}T10:00:00Z");
        let item = NewsItem {
            id: id.into(),
            kind: kind.into(),
            source: "Test".into(),
            title: format!("story {id}"),
            url: format!("https://example.invalid/{id}"),
            summary: String::new(),
            published_ts: ts.clone(),
            is_breaking: false,
            read_at: None,
            fetched_ts: ts,
        };
        db.upsert_news_item(&item).unwrap();
    }

    fn ticker_ids(items: &[NewsItem]) -> Vec<String> {
        items.iter().map(|i| i.id.clone()).collect()
    }

    fn kinds(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn ticker_balanced_six_stories_policy_off_two_per_kind_newest_first() {
        let db = Database::open_in_memory().unwrap();
        for (i, d) in [10u32, 11, 12, 13].iter().enumerate() {
            ticker_item(&db, &format!("m{i}"), "models", *d);
        }
        // A noisy datasets category must not dominate the ticker.
        for (i, d) in [1u32, 2, 3, 4, 5, 6, 7, 20].iter().enumerate() {
            ticker_item(&db, &format!("d{i}"), "datasets", *d);
        }
        for (i, d) in [14u32, 15, 16].iter().enumerate() {
            ticker_item(&db, &format!("t{i}"), "tools", *d);
        }
        ticker_item(&db, "p0", "policy", 22);
        let got = db.news_ticker_balanced(&kinds(&["models", "tools", "datasets"]), 2).unwrap();
        assert_eq!(ticker_ids(&got), vec!["m3", "m2", "t2", "t1", "d7", "d6"]);
        assert_eq!(got.len(), 6);
    }

    #[test]
    fn ticker_balanced_eight_stories_when_policy_enabled() {
        let db = Database::open_in_memory().unwrap();
        for (i, d) in [10u32, 11, 12].iter().enumerate() {
            ticker_item(&db, &format!("m{i}"), "models", *d);
            ticker_item(&db, &format!("t{i}"), "tools", *d);
            ticker_item(&db, &format!("d{i}"), "datasets", *d);
            ticker_item(&db, &format!("p{i}"), "policy", *d);
        }
        let got = db
            .news_ticker_balanced(&kinds(&["models", "tools", "datasets", "policy"]), 2)
            .unwrap();
        assert_eq!(ticker_ids(&got), vec!["m2", "m1", "t2", "t1", "d2", "d1", "p2", "p1"]);
        assert_eq!(got.len(), 8);
    }

    #[test]
    fn ticker_balanced_handles_kinds_with_fewer_than_two_stories() {
        let db = Database::open_in_memory().unwrap();
        ticker_item(&db, "m0", "models", 10);
        ticker_item(&db, "d0", "datasets", 9);
        ticker_item(&db, "d1", "datasets", 8);
        ticker_item(&db, "d2", "datasets", 7);
        // tools: none, models: one, policy: one
        ticker_item(&db, "p0", "policy", 6);
        let got = db
            .news_ticker_balanced(&kinds(&["models", "tools", "datasets", "policy"]), 2)
            .unwrap();
        assert_eq!(ticker_ids(&got), vec!["m0", "d0", "d1", "p0"]);
        // empty kinds list -> empty ticker
        assert!(db.news_ticker_balanced(&[], 2).unwrap().is_empty());
        // empty database -> empty ticker
        let empty = Database::open_in_memory().unwrap();
        assert!(empty.news_ticker_balanced(&kinds(&["models"]), 2).unwrap().is_empty());
    }
}

#[cfg(test)]
mod news_stored_row_normalization_tests {
    use super::*;

    fn legacy(id: &str, kind: &str, title: &str, url: &str, summary: &str) -> NewsItem {
        NewsItem {
            id: id.into(),
            kind: kind.into(),
            source: "legacy".into(),
            title: title.into(),
            url: url.into(),
            summary: summary.into(),
            published_ts: "2026-12-20T10:00:00Z".into(),
            is_breaking: false,
            read_at: None,
            fetched_ts: "2026-12-20T10:00:00Z".into(),
        }
    }

    #[test]
    fn already_stored_openface_and_json_rows_normalize_on_read_without_db_rewrite() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_news_item(&legacy(
            "d-old",
            "datasets",
            "HuggingFaceFW/fineweb-2 [isl_Latn]",
            "https://openface.co/api/v1/repos/dataset/HuggingFaceFW/fineweb-2?subset=isl_Latn",
            "Type: dataset | Tier: 1 | Seeders: 7 | Health: vulnerable | License: odc-by | Files: 26",
        ))
        .unwrap();
        db.upsert_news_item(&legacy(
            "m-old",
            "models",
            "google/gemma-4-31B-it",
            "https://openface.co/api/v1/repos/model/google/gemma-4-31B-it",
            "Type: model | Tier: 0 | Seeders: 14 | License: apache-2.0",
        ))
        .unwrap();
        db.upsert_news_item(&legacy(
            "t-old",
            "tools",
            "rc.1-v1.1.0",
            "https://github.com/NousResearch/hermes-agent/releases/tag/rc.1-v1.1.0",
            r#"{"attempt":1,"autopublish":false,"claimEpoch":1797977256,"commit":"0e…"#,
        ))
        .unwrap();
        db.upsert_news_item(&legacy(
            "p-old",
            "policy",
            "Export controls",
            "https://www.federalregister.gov/documents/2026/12/23/2026-26205/whistleblower-incentives-and-protections",
            "A notice.",
        ))
        .unwrap();

        let all = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into(), "tools".into(), "datasets".into(), "policy".into()],
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        let by_id = |id: &str| all.iter().find(|i| i.id == id).unwrap().clone();
        let d = by_id("d-old");
        assert_eq!(d.url, "https://huggingface.co/datasets/HuggingFaceFW/fineweb-2");
        assert!(d.summary.contains("Subset isl_Latn") && d.summary.contains("License: odc-by"), "{}", d.summary);
        assert_eq!(by_id("m-old").url, "https://huggingface.co/google/gemma-4-31B-it");
        let t = by_id("t-old");
        assert_eq!(t.url, "https://github.com/NousResearch/hermes-agent/releases/tag/rc.1-v1.1.0");
        assert!(!t.summary.starts_with('{'), "{}", t.summary);
        assert_eq!(
            by_id("p-old").url,
            "https://www.federalregister.gov/documents/2026/12/23/2026-26205/whistleblower-incentives-and-protections"
        );
        assert_eq!(db.get_news_item("d-old").unwrap().url, "https://huggingface.co/datasets/HuggingFaceFW/fineweb-2");
        let tick = db
            .news_ticker_balanced(&["models".into(), "tools".into(), "datasets".into()], 2)
            .unwrap();
        assert!(tick.iter().all(|i| !i.url.contains("openface.co/api")), "{tick:?}");

        // The stored rows themselves are untouched (no DB rewrite needed or performed).
        let conn = db.conn.lock().unwrap();
        let stored: String = conn
            .query_row("SELECT url FROM news_items WHERE id = 'd-old'", [], |r| r.get(0))
            .unwrap();
        assert!(stored.starts_with("https://openface.co/api/v1/repos/dataset/"));
    }
}

#[cfg(test)]
mod news_per_source_cap_tests {
    use super::*;

    fn story(source: &str, kind: &str, n: usize, minute_base: i64) -> NewsItem {
        // Higher n = newer. Timestamps are unique and ordered by n.
        let mins = minute_base + n as i64;
        let ts = format!("2026-12-{:02}T{:02}:{:02}:00Z", 1 + mins / 1440, (mins / 60) % 24, mins % 60);
        NewsItem {
            id: format!("{source}-{kind}-{n}"),
            kind: kind.into(),
            source: source.into(),
            title: format!("{source} story {n}"),
            url: format!("https://example.invalid/{source}/{kind}/{n}"),
            summary: format!("Summary {n} from {source}"),
            published_ts: ts.clone(),
            is_breaking: false,
            read_at: None,
            fetched_ts: ts,
        }
    }

    /// 40 newer NostrFace stories plus 10/8/6 older stories from three other models feeds,
    /// interleaved with tools/datasets stories from other feeds.
    fn seeded() -> Database {
        let db = Database::open_in_memory().unwrap();
        for n in 0..40 {
            db.upsert_news_item(&story("NostrFace RSS (new archives)", "models", n, 5000)).unwrap();
        }
        for n in 0..10 {
            db.upsert_news_item(&story("Hugging Face Blog", "models", n, 1000)).unwrap();
        }
        for n in 0..8 {
            db.upsert_news_item(&story("Ollama Blog", "models", n, 2000)).unwrap();
        }
        for n in 0..6 {
            db.upsert_news_item(&story("EleutherAI Blog", "models", n, 3000)).unwrap();
        }
        for n in 0..30 {
            db.upsert_news_item(&story("llama.cpp releases", "tools", n, 6000)).unwrap();
        }
        for n in 0..25 {
            db.upsert_news_item(&story("Common Crawl Blog", "datasets", n, 4000)).unwrap();
        }
        db
    }

    fn count_source(items: &[NewsItem], source: &str) -> usize {
        items.iter().filter(|i| i.source == source).count()
    }

    fn assert_newest_first(items: &[NewsItem]) {
        for w in items.windows(2) {
            let a = (&w[0].published_ts, &w[0].fetched_ts);
            let b = (&w[1].published_ts, &w[1].fetched_ts);
            assert!(a >= b, "not newest-first: {a:?} then {b:?}");
        }
    }

    #[test]
    fn browsing_models_caps_high_volume_feed_and_surfaces_other_feeds() {
        let db = seeded();
        let items = db
            .list_news(&NewsQuery { kinds: vec!["models".into()], limit: 100, ..Default::default() })
            .unwrap();
        assert_eq!(count_source(&items, "NostrFace RSS (new archives)"), NEWS_BROWSE_PER_SOURCE_CAP);
        assert_eq!(count_source(&items, "Hugging Face Blog"), 10);
        assert_eq!(count_source(&items, "Ollama Blog"), 8);
        assert_eq!(count_source(&items, "EleutherAI Blog"), 6);
        assert_eq!(items.len(), 15 + 10 + 8 + 6);
        assert!(items.iter().all(|i| i.kind == "models"));
        // The kept NostrFace stories are its 15 newest (n = 25..39).
        let mut kept: Vec<usize> = items
            .iter()
            .filter(|i| i.source == "NostrFace RSS (new archives)")
            .map(|i| i.title.rsplit(' ').next().unwrap().parse().unwrap())
            .collect();
        kept.sort_unstable();
        assert_eq!(kept, (25..40).collect::<Vec<_>>());
        assert_newest_first(&items);
    }

    #[test]
    fn browsing_all_categories_caps_each_source_across_kinds() {
        let db = seeded();
        let kinds: Vec<String> = ["models", "tools", "datasets"].iter().map(|k| k.to_string()).collect();
        let items = db.list_news(&NewsQuery { kinds: kinds.clone(), limit: 100, ..Default::default() }).unwrap();
        assert_eq!(count_source(&items, "NostrFace RSS (new archives)"), 15);
        assert_eq!(count_source(&items, "llama.cpp releases"), 15);
        assert_eq!(count_source(&items, "Common Crawl Blog"), 15);
        assert_eq!(count_source(&items, "Hugging Face Blog"), 10);
        assert_eq!(count_source(&items, "Ollama Blog"), 8);
        assert_eq!(count_source(&items, "EleutherAI Blog"), 6);
        assert_newest_first(&items);

        // Whitespace-only query counts as browsing, so the cap still applies.
        let ws = db
            .list_news(&NewsQuery { q: Some("   ".into()), kinds, limit: 100, ..Default::default() })
            .unwrap();
        assert_eq!(ws.len(), items.len());
    }

    #[test]
    fn search_queries_are_not_capped_per_source() {
        let db = seeded();
        let hits = db
            .list_news(&NewsQuery {
                q: Some("NostrFace".into()),
                kinds: vec!["models".into()],
                limit: 100,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), 40, "search must return every matching stored story");
        assert_eq!(count_source(&hits, "NostrFace RSS (new archives)"), 40);
        assert_newest_first(&hits);

        let by_title = db
            .list_news(&NewsQuery {
                q: Some("story".into()),
                kinds: vec!["models".into()],
                limit: 500,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_title.len(), 40 + 10 + 8 + 6);
        assert_newest_first(&by_title);
    }

    #[test]
    fn uncapped_listing_counts_every_stored_story() {
        let db = seeded();
        let kinds: Vec<String> = ["models", "tools", "datasets"].iter().map(|k| k.to_string()).collect();
        let all = db.list_news_uncapped(&NewsQuery { kinds, limit: 500, ..Default::default() }).unwrap();
        assert_eq!(all.len(), 40 + 10 + 8 + 6 + 30 + 25);
        assert_newest_first(&all);
    }

    #[test]
    fn browse_limit_applies_after_cap_and_keeps_newest_first() {
        let db = seeded();
        let items = db
            .list_news(&NewsQuery { kinds: vec!["models".into()], limit: 20, ..Default::default() })
            .unwrap();
        assert_eq!(items.len(), 20);
        assert_newest_first(&items);
        // Default limit (0 -> 100) behaves like the API default.
        let def = db.list_news(&NewsQuery { kinds: vec!["models".into()], ..Default::default() }).unwrap();
        assert_eq!(def.len(), 39);
    }

    fn mark_read(db: &Database, id: &str) {
        db.mark_news_read(id).unwrap();
    }

    #[test]
    fn single_source_filter_returns_only_that_source_and_bypasses_browse_cap() {
        let db = seeded();
        // NostrFace has 40 stories; browsing caps it at 15, drilling in must not.
        let items = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into()],
                limit: 100,
                source: Some("NostrFace RSS (new archives)".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(items.len(), 40);
        assert!(items.iter().all(|i| i.source == "NostrFace RSS (new archives)"));
        assert_newest_first(&items);
        assert!(items.len() > NEWS_BROWSE_PER_SOURCE_CAP);

        // Whitespace around the source is trimmed; blank means "all sources".
        let trimmed = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into()],
                limit: 100,
                source: Some("  NostrFace RSS (new archives) ".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(trimmed.len(), 40);
        let blank = db
            .list_news(&NewsQuery { kinds: vec!["models".into()], limit: 100, source: Some("   ".into()), ..Default::default() })
            .unwrap();
        assert_eq!(count_source(&blank, "NostrFace RSS (new archives)"), NEWS_BROWSE_PER_SOURCE_CAP);
    }

    #[test]
    fn single_source_filter_is_not_starved_by_newer_items_from_other_feeds() {
        let db = seeded();
        // llama.cpp (tools, minute_base 6000) is newer than every Hugging Face story
        // (models, minute_base 1000). With a tiny limit, filtering by source in SQL
        // before LIMIT must still return the older Hugging Face stories.
        let items = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into(), "tools".into(), "datasets".into()],
                limit: 5,
                source: Some("Hugging Face Blog".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(items.len(), 5);
        assert!(items.iter().all(|i| i.source == "Hugging Face Blog"));
        let all_hf = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into(), "tools".into()],
                limit: 100,
                source: Some("Hugging Face Blog".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(all_hf.len(), 10);
    }

    #[test]
    fn single_source_filter_combines_with_kinds_search_and_read_state() {
        let db = seeded();
        // kinds: asking for a source under a kind it does not belong to yields nothing.
        let wrong_kind = db
            .list_news(&NewsQuery {
                kinds: vec!["tools".into()],
                limit: 100,
                source: Some("Hugging Face Blog".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(wrong_kind.is_empty());

        // q: search narrows within the selected source only.
        let searched = db
            .list_news(&NewsQuery {
                q: Some("story 3".into()),
                kinds: vec!["models".into(), "tools".into()],
                limit: 100,
                source: Some("NostrFace RSS (new archives)".into()),
                ..Default::default()
            })
            .unwrap();
        // "story 3" matches 3 and 30..39 => 11 stories, all from NostrFace.
        assert_eq!(searched.len(), 11);
        assert!(searched.iter().all(|i| i.source == "NostrFace RSS (new archives)" && i.title.contains("story 3")));

        // Read state is carried on each returned row, so the All / Unread / Read
        // view filter can split a single source's stories.
        mark_read(&db, "Hugging Face Blog-models-1");
        mark_read(&db, "Hugging Face Blog-models-2");
        let hf = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into()],
                limit: 100,
                source: Some("Hugging Face Blog".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hf.len(), 10);
        assert_eq!(hf.iter().filter(|i| i.read_at.is_some()).count(), 2);
        assert_eq!(hf.iter().filter(|i| i.read_at.is_none()).count(), 8);
    }

    #[test]
    fn single_source_filter_respects_policy_kind_gating() {
        let db = seeded();
        for n in 0..20 {
            db.upsert_news_item(&story("OIF AI Legislation Tracker", "policy", n, 7000)).unwrap();
        }
        // Caller (daemon) passes policy-filtered kinds when opted out: policy source hidden.
        let opted_out = db
            .list_news(&NewsQuery {
                kinds: vec!["models".into(), "tools".into(), "datasets".into()],
                limit: 100,
                source: Some("OIF AI Legislation Tracker".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(opted_out.is_empty());
        let opted_in = db
            .list_news(&NewsQuery {
                kinds: vec!["policy".into()],
                limit: 100,
                source: Some("OIF AI Legislation Tracker".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(opted_in.len(), 20);
    }
}

#[cfg(test)]
mod replaced_starter_feed_tests {
    use super::*;

    fn item(id: &str, source: &str, url: &str) -> NewsItem {
        NewsItem {
            id: id.into(),
            kind: "policy".into(),
            source: source.into(),
            title: format!("Story {id}"),
            url: url.into(),
            summary: String::new(),
            published_ts: "2026-12-20T00:00:00+00:00".into(),
            is_breaking: false,
            read_at: None,
            fetched_ts: "2026-12-24T00:00:00+00:00".into(),
        }
    }

    fn count_source(db: &Database, source: &str) -> i64 {
        let conn = db.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM news_items WHERE source = ?1", params![source], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn ars_technica_ai_starter_feed_replaces_tech_policy() {
        let feeds = crate::news::starter_feeds();
        let ars: Vec<_> = feeds.iter().filter(|f| f.id == "ars-tech-policy" || f.name.contains("Ars Technica")).collect();
        assert_eq!(ars.len(), 1, "exactly one Ars Technica starter feed");
        assert_eq!(ars[0].name, "Ars Technica AI");
        assert_eq!(ars[0].url, "https://arstechnica.com/ai/feed/");
        assert_eq!(ars[0].kind, crate::news::NewsKind::Policy);
        assert!(feeds.iter().all(|f| !f.url.contains("tech-policy")), "old Tech Policy URL must not remain");
        assert!(!crate::news::STARTER_NEWS_FEEDS_JSON.contains("arstechnica/tech-policy"));
    }

    #[test]
    fn startup_sync_purges_old_ars_tech_policy_items_and_cache() {
        let dir = std::env::temp_dir().join(format!("omog-ars-migrate-{}-{}", std::process::id(), Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("omog.db");
        {
            let db = Database::open(&path).unwrap();
            // Old live state: Tech Policy stories under the old name (+ dash variants), same feed id.
            db.upsert_news_item(&item("a1", "Ars Technica Tech Policy", "https://arstechnica.com/tech-policy/2026/12/x/")).unwrap();
            db.upsert_news_item(&item("a2", "Ars Technica Tech Policy", "https://arstechnica.com/ai/2026/12/y/")).unwrap();
            db.upsert_news_item(&item("a3", "Ars Technica — Tech Policy", "https://arstechnica.com/tech-policy/2026/12/z/")).unwrap();
            db.upsert_news_item(&item("e1", "EFF Deeplinks", "https://eff.org/1")).unwrap();
            db.set_news_feed_cache_for_url(
                "ars-tech-policy",
                "https://feeds.arstechnica.com/arstechnica/tech-policy",
                Some("old-etag"),
                None,
            )
            .unwrap();
        }
        // Daemon restart on the new build: startup sync runs in Database::open.
        let db = Database::open(&path).unwrap();
        assert_eq!(count_source(&db, "Ars Technica Tech Policy"), 0);
        assert_eq!(count_source(&db, "Ars Technica — Tech Policy"), 0);
        assert_eq!(count_source(&db, "EFF Deeplinks"), 1, "other feeds untouched");
        assert!(db.get_news_feed_cache("ars-tech-policy").unwrap().is_none(), "old validators dropped");

        // After refresh from the new AI URL, fresh Ars Technica AI stories survive later restarts.
        db.upsert_news_item(&item("n1", "Ars Technica AI", "https://arstechnica.com/ai/2026/12/new/")).unwrap();
        db.set_news_feed_cache_for_url("ars-tech-policy", "https://arstechnica.com/ai/feed/", Some("new-etag"), None)
            .unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(count_source(&db, "Ars Technica AI"), 1);
        assert!(db.get_news_feed_cache("ars-tech-policy").unwrap().is_some());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_sync_purges_same_name_items_when_only_url_changed_and_old_feed_ids() {
        let db = Database::open_in_memory().unwrap();
        // Simulate a URL-only change under the same id: cache still records an old URL.
        db.upsert_news_item(&item("s1", "Ars Technica AI", "https://arstechnica.com/tech-policy/2026/12/old/")).unwrap();
        db.set_news_feed_cache_for_url("ars-tech-policy", "https://arstechnica.com/tech-policy/feed/", Some("e"), None)
            .unwrap();
        // Old feed id row (id changed case).
        {
            let conn = db.conn.lock().unwrap();
            conn.execute("INSERT INTO news_items (id, kind, source, title, url, summary, published_ts, is_breaking, fetched_ts) VALUES ('o1','policy','ars-tech-policy','Old','https://x/','','2026-12-01T00:00:00+00:00',0,'2026-12-01T00:00:00+00:00')", []).unwrap();
            purge_replaced_starter_news(&conn).unwrap();
        }
        assert_eq!(count_source(&db, "Ars Technica AI"), 0);
        assert_eq!(count_source(&db, "ars-tech-policy"), 0);
        assert!(db.get_news_feed_cache("ars-tech-policy").unwrap().is_none());
    }
}

#[cfg(test)]
mod retired_starter_feed_tests {
    use super::*;

    fn item(id: &str, source: &str, url: &str) -> NewsItem {
        NewsItem {
            id: id.into(),
            kind: "policy".into(),
            source: source.into(),
            title: format!("Story {id}"),
            url: url.into(),
            summary: String::new(),
            published_ts: "2026-12-20T00:00:00+00:00".into(),
            is_breaking: false,
            read_at: None,
            fetched_ts: "2026-12-24T00:00:00+00:00".into(),
        }
    }

    fn count_source(db: &Database, source: &str) -> i64 {
        let conn = db.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM news_items WHERE source = ?1", params![source], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn chinatalk_is_dropped_from_policy_starter_feeds() {
        let feeds = crate::news::starter_feeds();
        assert_eq!(feeds.len(), 33);
        assert_eq!(feeds.iter().filter(|f| f.kind == crate::news::NewsKind::Policy).count(), 8);
        assert!(feeds.iter().all(|f| f.id != "chinatalk" && !f.url.contains("chinatalk")));
    }

    #[test]
    fn startup_sync_purges_retired_chinatalk_feed_and_items_but_keeps_custom_feeds() {
        let dir = std::env::temp_dir().join(format!("omog-chinatalk-retire-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("omog.db");
        {
            let db = Database::open(&path).unwrap();
            db.upsert_news_item(&item("c1", "ChinaTalk", "https://www.chinatalk.media/p/one")).unwrap();
            db.upsert_news_item(&item("c2", "ChinaTalk", "https://www.chinatalk.media/p/two")).unwrap();
            db.upsert_news_item(&item("c3", "chinatalk", "https://www.chinatalk.media/p/three")).unwrap();
            // User custom feeds (custom-* ids) must survive, including one with its own name.
            db.upsert_news_item(&item("u1", "My Lab Blog", "https://lab.example/1")).unwrap();
            db.upsert_news_item(&item("e1", "EFF Deeplinks", "https://eff.org/1")).unwrap();
            db.set_news_feed_cache_for_url("chinatalk", "https://www.chinatalk.media/feed", Some("ct-etag"), None)
                .unwrap();
            db.set_news_feed_cache_for_url("custom-my-lab-blog", "https://lab.example/feed", Some("u-etag"), None)
                .unwrap();
        }
        // Daemon restart: startup sync runs in Database::open.
        let db = Database::open(&path).unwrap();
        assert_eq!(count_source(&db, "ChinaTalk"), 0, "retired ChinaTalk stories must be purged");
        assert_eq!(count_source(&db, "chinatalk"), 0);
        assert!(db.get_news_feed_cache("chinatalk").unwrap().is_none(), "retired ChinaTalk feed row must be purged");
        assert_eq!(count_source(&db, "My Lab Blog"), 1, "custom feed stories untouched");
        assert!(db.get_news_feed_cache("custom-my-lab-blog").unwrap().is_some(), "custom feed row untouched");
        assert_eq!(count_source(&db, "EFF Deeplinks"), 1);
        // Idempotent on the next restart.
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(count_source(&db, "My Lab Blog"), 1);
        assert!(db.get_news_feed_cache("custom-my-lab-blog").unwrap().is_some());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn startup_sync_purges_retired_chinatalk_items_and_cache() {
        let dir = std::env::temp_dir().join(format!("omog-chinatalk-retire-{}-{}", std::process::id(), Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("omog.db");
        {
            let db = Database::open(&path).unwrap();
            // Old live state: ChinaTalk stories under its name, its id, and a host-only match.
            db.upsert_news_item(&item("c1", "ChinaTalk", "https://www.chinatalk.media/p/one")).unwrap();
            db.upsert_news_item(&item("c2", "chinatalk", "https://example.org/mirror")).unwrap();
            db.upsert_news_item(&item("c3", "China Talk Weekly", "https://chinatalk.media/p/three")).unwrap();
            // Other feeds that must survive.
            db.upsert_news_item(&item("e1", "EFF Deeplinks", "https://eff.org/1")).unwrap();
            db.upsert_news_item(&item("n1", "Ars Technica AI", "https://arstechnica.com/ai/2026/12/new/")).unwrap();
            db.set_news_feed_cache_for_url("chinatalk", "https://www.chinatalk.media/feed", Some("ct-etag"), None)
                .unwrap();
            db.set_news_feed_cache_for_url("custom-china-mirror", "https://chinatalk.media/feed/", Some("m"), None)
                .unwrap();
            db.set_news_feed_cache_for_url("eff-deeplinks", "https://www.eff.org/rss/updates.xml", Some("eff"), None)
                .unwrap();
            db.set_news_feed_cache_for_url("ars-tech-policy", "https://arstechnica.com/ai/feed/", Some("ars"), None)
                .unwrap();
            // Old Ars Technica Tech Policy rows seeded alongside, so both cleanups run together.
            db.upsert_news_item(&item("a1", "Ars Technica Tech Policy", "https://arstechnica.com/tech-policy/2026/12/x/")).unwrap();
        }
        let feeds = crate::news::starter_feeds();
        assert!(feeds.iter().all(|f| f.id != "chinatalk" && !f.url.contains("chinatalk")), "ChinaTalk dropped from starters");
        assert_eq!(feeds.len(), 33);

        // Daemon restart on the new build: startup sync runs in Database::open.
        let db = Database::open(&path).unwrap();
        assert_eq!(count_source(&db, "ChinaTalk"), 0);
        assert_eq!(count_source(&db, "chinatalk"), 0);
        assert_eq!(count_source(&db, "China Talk Weekly"), 0);
        assert_eq!(count_source(&db, "Ars Technica Tech Policy"), 0);
        assert_eq!(count_source(&db, "EFF Deeplinks"), 1, "other feeds untouched");
        assert_eq!(count_source(&db, "Ars Technica AI"), 1, "other feeds untouched");
        assert!(db.get_news_feed_cache("chinatalk").unwrap().is_none(), "ChinaTalk cache/status dropped");
        assert!(db.get_news_feed_cache("custom-china-mirror").unwrap().is_none(), "chinatalk.media cache dropped by URL");
        assert!(db.get_news_feed_cache("eff-deeplinks").unwrap().is_some(), "other cache untouched");
        assert!(db.get_news_feed_cache("ars-tech-policy").unwrap().is_some(), "other cache untouched");
        drop(db);
        // Idempotent on the next restart.
        let db = Database::open(&path).unwrap();
        assert_eq!(count_source(&db, "EFF Deeplinks"), 1);
        assert_eq!(count_source(&db, "Ars Technica AI"), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
