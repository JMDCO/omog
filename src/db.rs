use crate::error::{OmogError, Result};
use crate::verify::QuarantineReport;
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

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
                vetting_status TEXT NOT NULL DEFAULT 'vetted'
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

            CREATE INDEX IF NOT EXISTS idx_variants_infohash_v1 ON variants(infohash_v1);
            CREATE INDEX IF NOT EXISTS idx_variants_infohash_v2 ON variants(infohash_v2);
            "#,
        )?;

        // Idempotent upgrades for existing Milestone 1 SQLite databases
        ensure_column(&conn, "catalog_items", "item_type", "TEXT NOT NULL DEFAULT 'model'");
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

        ensure_column(&conn, "variants", "magnet_v2_only", "INTEGER NOT NULL DEFAULT 0");
        ensure_column(&conn, "variants", "terms_accepted_at", "TEXT");
        ensure_column(&conn, "variants", "trust_source", "TEXT NOT NULL DEFAULT 'unverified'");
        ensure_column(&conn, "variants", "packing_version", "TEXT");
        ensure_column(&conn, "variants", "webseeds_json", "TEXT NOT NULL DEFAULT '[]'");
        ensure_column(&conn, "variants", "badges_json", "TEXT NOT NULL DEFAULT '[]'");

        ensure_column(&conn, "transfers", "vetting_status", "TEXT NOT NULL DEFAULT 'vetted'");
        ensure_column(&conn, "agent_queue", "terms_accepted_at", "TEXT");
        ensure_column(&conn, "library_entries", "item_type", "TEXT NOT NULL DEFAULT 'model'");
        ensure_column(&conn, "library_entries", "vetting_status", "TEXT NOT NULL DEFAULT 'vetted'");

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

    pub fn upsert_catalog_item(&self, item: &CatalogItem) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let legacy_type = if item.item_type == "tool" { "tool" } else { "weight" };
        conn.execute(
            r#"
            INSERT INTO catalog_items (
                id, asset_type, item_type, slug, org, name, category, repo_id, version, revision,
                family, summary, license, platforms_json, formats_json, packages_json,
                upstream_status, trust_source, badges_json, tags_json, source_adapter,
                release_ts, min_vram_gb, vetting_status
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21,
                ?22, ?23, ?24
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
                vetting_status = excluded.vetting_status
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
            ],
        )?;
        Ok(())
    }

    /// Upserts a variant, deduplicating by `infohash_v1` or `infohash_v2` across hubs (MPS v1.1 merge).
    /// Returns `true` if merged into an existing cross-hub swarm entry.
    pub fn upsert_variant(&self, v: &VariantRecord) -> Result<bool> {
        let conn = self.conn.lock().expect("db lock poisoned");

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
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut sql = String::from(
            "SELECT id, item_type, slug, org, name, category, repo_id, version, revision,
                    family, summary, license, platforms_json, formats_json, packages_json,
                    upstream_status, trust_source, badges_json, tags_json, source_adapter,
                    release_ts, min_vram_gb, vetting_status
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
        if let Some(q) = query
            && !q.trim().is_empty()
        {
            sql.push_str(" AND (lower(name) LIKE ? OR lower(org) LIKE ? OR lower(summary) LIKE ? OR lower(tags_json) LIKE ? OR lower(category) LIKE ? OR lower(slug) LIKE ? OR lower(id) LIKE ? OR lower(repo_id) LIKE ?)");
            let pat = format!("%{}%", q.trim().to_ascii_lowercase());
            for _ in 0..8 {
                bind_vals.push(pat.clone());
            }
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
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn inspect_item(&self, item_id: &str) -> Result<InspectView> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let item = conn
            .query_row(
                "SELECT id, item_type, slug, org, name, category, repo_id, version, revision,
                        family, summary, license, platforms_json, formats_json, packages_json,
                        upstream_status, trust_source, badges_json, tags_json, source_adapter,
                        release_ts, min_vram_gb, vetting_status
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
             FROM variants WHERE item_id = ?1 ORDER BY size_bytes ASC",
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
                uploaded_bytes_total, ratio, seed_rule_id, vetting_status, updated_ts
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(id) DO UPDATE SET
                stage = excluded.stage,
                target_tier = excluded.target_tier,
                progress_bytes = excluded.progress_bytes,
                total_bytes = excluded.total_bytes,
                uploaded_bytes_total = excluded.uploaded_bytes_total,
                ratio = excluded.ratio,
                seed_rule_id = excluded.seed_rule_id,
                vetting_status = excluded.vetting_status,
                updated_ts = excluded.updated_ts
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
            ],
        )?;
        Ok(())
    }

    pub fn list_transfers(&self) -> Result<Vec<TransferRecord>> {
        self.list_transfers_filtered(None)
    }

    pub fn list_transfers_filtered(&self, vetting_filter: Option<&str>) -> Result<Vec<TransferRecord>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut sql = String::from(
            "SELECT t.id, t.variant_id, t.stage, t.target_tier, t.progress_bytes, t.total_bytes,
                    t.uploaded_bytes_total, t.ratio, t.seed_rule_id, t.vetting_status, t.updated_ts,
                    qr.failing_file, qr.check_name, qr.severity, qr.reason, qr.remediation_steps_json, qr.quarantined_at
             FROM transfers t
             LEFT JOIN quarantine_reports qr ON qr.transfer_id = t.id
             WHERE 1=1",
        );
        let mut binds: Vec<String> = Vec::new();
        if let Some(vf) = vetting_filter
            && vf != "all"
            && !vf.is_empty()
        {
            sql.push_str(" AND t.vetting_status = ?");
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
        };

        conn.execute(
            r#"
            INSERT INTO agent_queue (
                req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level,
                terms_gated, terms_accepted_at, has_pickle, status, created_ts
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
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
            ],
        )?;
        Ok(item)
    }

    pub fn list_queue(&self) -> Result<Vec<AgentQueueItem>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level,
                    terms_gated, terms_accepted_at, has_pickle, status, created_ts
             FROM agent_queue ORDER BY created_ts DESC",
        )?;
        let rows = stmt.query_map([], |r| {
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
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn set_queue_status(&self, req_id: &str, new_status: &str) -> Result<AgentQueueItem> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let updated = conn.execute(
            "UPDATE agent_queue SET status = ?2 WHERE req_id = ?1",
            params![req_id, new_status],
        )?;
        if updated == 0 {
            return Err(OmogError::NotFound(format!("queue request '{req_id}'")));
        }
        conn.query_row(
            "SELECT req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level,
                    terms_gated, terms_accepted_at, has_pickle, status, created_ts
             FROM agent_queue WHERE req_id = ?1",
            params![req_id],
            |r| {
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
                })
            },
        )
        .map_err(OmogError::Db)
    }

    pub fn upsert_library_entry(&self, entry: &LibraryEntry) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let legacy_type = if entry.item_type == "tool" { "tool" } else { "weight" };
        conn.execute(
            r#"
            INSERT INTO library_entries (
                id, asset_type, item_type, category, dest_path, verified_sha256,
                header_check, vetting_status, ready_for_json, seeding_active, added_ts
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(id) DO UPDATE SET
                item_type = excluded.item_type,
                category = excluded.category,
                dest_path = excluded.dest_path,
                verified_sha256 = excluded.verified_sha256,
                header_check = excluded.header_check,
                vetting_status = excluded.vetting_status,
                ready_for_json = excluded.ready_for_json,
                seeding_active = excluded.seeding_active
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
                    qr.failing_file, qr.check_name, qr.severity, qr.reason, qr.remediation_steps_json, qr.quarantined_at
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
    }
}
