use crate::error::{OmogError, Result};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    pub asset_type: String, // "weight" | "tool"
    pub org: String,
    pub name: String,
    pub family: String,
    pub summary: String,
    pub license: String,
    pub tags_json: String,
    pub source_adapter: String,
    pub release_ts: String,
    pub min_vram_gb: f32,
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
    pub seeds: u32,
    pub leechers: u32,
    pub has_pickle: bool,
    pub terms_gated: bool,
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
    pub updated_ts: String,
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
    pub has_pickle: bool,
    pub status: String, // pending | approved | auto_approved | rejected
    pub created_ts: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub id: String,
    pub asset_type: String,
    pub category: String,
    pub dest_path: String,
    pub verified_sha256: String,
    pub header_check: String,
    pub ready_for_json: String,
    pub seeding_active: bool,
    pub added_ts: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectView {
    pub item: CatalogItem,
    pub variants: Vec<VariantRecord>,
}

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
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
                asset_type TEXT NOT NULL CHECK(asset_type IN ('weight', 'tool')),
                org TEXT NOT NULL,
                name TEXT NOT NULL,
                family TEXT NOT NULL,
                summary TEXT NOT NULL,
                license TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                source_adapter TEXT NOT NULL,
                release_ts TEXT NOT NULL,
                min_vram_gb REAL NOT NULL DEFAULT 0.0
            );

            CREATE TABLE IF NOT EXISTS variants (
                id TEXT PRIMARY KEY,
                item_id TEXT NOT NULL REFERENCES catalog_items(id) ON DELETE CASCADE,
                infohash_v1 TEXT,
                infohash_v2 TEXT,
                quant_label TEXT,
                files_json TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                est_vram_gb REAL NOT NULL,
                est_kv_gb_per_8k REAL NOT NULL,
                magnet_uri TEXT NOT NULL,
                seeds INTEGER NOT NULL DEFAULT 0,
                leechers INTEGER NOT NULL DEFAULT 0,
                has_pickle INTEGER NOT NULL DEFAULT 0,
                terms_gated INTEGER NOT NULL DEFAULT 0,
                trust_json TEXT NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_variants_ih_v1 ON variants(infohash_v1) WHERE infohash_v1 IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_variants_ih_v2 ON variants(infohash_v2) WHERE infohash_v2 IS NOT NULL;

            CREATE TABLE IF NOT EXISTS seed_rules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                rare_seed_threshold INTEGER NOT NULL DEFAULT 5,
                max_ratio REAL NOT NULL DEFAULT 3.0,
                nvme_quota_gb INTEGER NOT NULL DEFAULT 250,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS transfers (
                id TEXT PRIMARY KEY,
                variant_id TEXT NOT NULL REFERENCES variants(id),
                stage TEXT NOT NULL CHECK(stage IN ('queued','downloading','verifying','quarantined','promoting','seeding','paused','error')),
                target_tier TEXT NOT NULL CHECK(target_tier IN ('nvme_staging','hdd_weights','hdd_tools')),
                progress_bytes INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL DEFAULT 0,
                uploaded_bytes_total INTEGER NOT NULL DEFAULT 0,
                ratio REAL NOT NULL DEFAULT 0.0,
                seed_rule_id TEXT REFERENCES seed_rules(id),
                updated_ts TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS agent_queue (
                req_id TEXT PRIMARY KEY,
                agent_id TEXT NOT NULL,
                reason TEXT NOT NULL,
                variant_id TEXT NOT NULL REFERENCES variants(id),
                fits_rig INTEGER NOT NULL DEFAULT 1,
                peer_health TEXT NOT NULL,
                trust_level TEXT NOT NULL,
                terms_gated INTEGER NOT NULL DEFAULT 0,
                has_pickle INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL CHECK(status IN ('pending','approved','auto_approved','rejected')),
                created_ts TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS library_entries (
                id TEXT PRIMARY KEY,
                asset_type TEXT NOT NULL CHECK(asset_type IN ('weight', 'tool')),
                category TEXT NOT NULL,
                dest_path TEXT NOT NULL UNIQUE,
                verified_sha256 TEXT NOT NULL,
                header_check TEXT NOT NULL,
                ready_for_json TEXT NOT NULL,
                seeding_active INTEGER NOT NULL DEFAULT 0,
                added_ts TEXT NOT NULL
            );
            "#,
        )?;

        // Ensure default Give-Back Seeding Rule exists.
        conn.execute(
            "INSERT OR IGNORE INTO seed_rules (id, name, rare_seed_threshold, max_ratio, nvme_quota_gb, enabled) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params!["default-giveback", "Rare Swarm Give-Back (<5 seeds)", 5u32, 3.0f64, 250i64, 1i32],
        )?;
        Ok(())
    }

    pub fn upsert_catalog_item(&self, item: &CatalogItem) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            r#"INSERT INTO catalog_items
               (id, asset_type, org, name, family, summary, license, tags_json, source_adapter, release_ts, min_vram_gb)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
               ON CONFLICT(id) DO UPDATE SET
                 summary=excluded.summary, license=excluded.license, tags_json=excluded.tags_json,
                 release_ts=excluded.release_ts, min_vram_gb=excluded.min_vram_gb"#,
            params![
                item.id, item.asset_type, item.org, item.name, item.family, item.summary,
                item.license, item.tags_json, item.source_adapter, item.release_ts, item.min_vram_gb
            ],
        )?;
        Ok(())
    }

    /// Upsert variant with Model Packing Standard v1.1 cross-hub infohash deduplication.
    pub fn upsert_variant(&self, v: &VariantRecord) -> Result<String> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let existing_id: Option<String> = if let Some(ref ih1) = v.infohash_v1 {
            conn.query_row(
                "SELECT id FROM variants WHERE infohash_v1 = ?1",
                params![ih1],
                |r| r.get(0),
            )
            .optional()?
        } else if let Some(ref ih2) = v.infohash_v2 {
            conn.query_row(
                "SELECT id FROM variants WHERE infohash_v2 = ?1",
                params![ih2],
                |r| r.get(0),
            )
            .optional()?
        } else {
            None
        };

        if let Some(eid) = existing_id {
            conn.execute(
                r#"UPDATE variants SET
                     seeds = MAX(seeds, ?1),
                     leechers = MAX(leechers, ?2),
                     quant_label = COALESCE(quant_label, ?3),
                     has_pickle = MAX(has_pickle, ?4),
                     terms_gated = MAX(terms_gated, ?5)
                   WHERE id = ?6"#,
                params![
                    v.seeds,
                    v.leechers,
                    v.quant_label,
                    i32::from(v.has_pickle),
                    i32::from(v.terms_gated),
                    eid
                ],
            )?;
            return Ok(eid);
        }

        conn.execute(
            r#"INSERT INTO variants
               (id, item_id, infohash_v1, infohash_v2, quant_label, files_json, size_bytes, est_vram_gb, est_kv_gb_per_8k, magnet_uri, seeds, leechers, has_pickle, terms_gated, trust_json)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
               ON CONFLICT(id) DO UPDATE SET seeds=excluded.seeds, leechers=excluded.leechers"#,
            params![
                v.id, v.item_id, v.infohash_v1, v.infohash_v2, v.quant_label, v.files_json,
                v.size_bytes as i64, v.est_vram_gb, v.est_kv_gb_per_8k, v.magnet_uri,
                v.seeds, v.leechers, i32::from(v.has_pickle), i32::from(v.terms_gated), v.trust_json
            ],
        )?;
        Ok(v.id.clone())
    }

    pub fn list_catalog(&self, asset_type: Option<&str>, query: Option<&str>) -> Result<Vec<CatalogItem>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, asset_type, org, name, family, summary, license, tags_json, source_adapter, release_ts, min_vram_gb FROM catalog_items ORDER BY release_ts DESC, name ASC",
        )?;
        let q_lower = query.map(|s| s.to_ascii_lowercase());
        let rows = stmt.query_map([], |r| {
            Ok(CatalogItem {
                id: r.get(0)?,
                asset_type: r.get(1)?,
                org: r.get(2)?,
                name: r.get(3)?,
                family: r.get(4)?,
                summary: r.get(5)?,
                license: r.get(6)?,
                tags_json: r.get(7)?,
                source_adapter: r.get(8)?,
                release_ts: r.get(9)?,
                min_vram_gb: r.get(10)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let item = row?;
            if let Some(at) = asset_type
                && at != "all"
                && item.asset_type != at
            {
                continue;
            }
            if let Some(ref ql) = q_lower {
                let hay = format!("{} {} {} {} {}", item.id, item.org, item.name, item.family, item.summary).to_ascii_lowercase();
                if !hay.contains(ql) {
                    continue;
                }
            }
            out.push(item);
        }
        Ok(out)
    }

    pub fn inspect_item(&self, id: &str) -> Result<InspectView> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let item = conn
            .query_row(
                "SELECT id, asset_type, org, name, family, summary, license, tags_json, source_adapter, release_ts, min_vram_gb FROM catalog_items WHERE id = ?1",
                params![id],
                |r| {
                    Ok(CatalogItem {
                        id: r.get(0)?,
                        asset_type: r.get(1)?,
                        org: r.get(2)?,
                        name: r.get(3)?,
                        family: r.get(4)?,
                        summary: r.get(5)?,
                        license: r.get(6)?,
                        tags_json: r.get(7)?,
                        source_adapter: r.get(8)?,
                        release_ts: r.get(9)?,
                        min_vram_gb: r.get(10)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| OmogError::NotFound(format!("catalog item '{id}'")))?;

        let mut stmt = conn.prepare(
            "SELECT id, item_id, infohash_v1, infohash_v2, quant_label, files_json, size_bytes, est_vram_gb, est_kv_gb_per_8k, magnet_uri, seeds, leechers, has_pickle, terms_gated, trust_json FROM variants WHERE item_id = ?1 ORDER BY size_bytes ASC",
        )?;
        let variants = stmt
            .query_map(params![id], |r| {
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
                    seeds: r.get(10)?,
                    leechers: r.get(11)?,
                    has_pickle: r.get::<_, i32>(12)? != 0,
                    terms_gated: r.get::<_, i32>(13)? != 0,
                    trust_json: r.get(14)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(InspectView { item, variants })
    }

    pub fn get_variant(&self, variant_id: &str) -> Result<VariantRecord> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.query_row(
            "SELECT id, item_id, infohash_v1, infohash_v2, quant_label, files_json, size_bytes, est_vram_gb, est_kv_gb_per_8k, magnet_uri, seeds, leechers, has_pickle, terms_gated, trust_json FROM variants WHERE id = ?1",
            params![variant_id],
            |r| {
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
                    seeds: r.get(10)?,
                    leechers: r.get(11)?,
                    has_pickle: r.get::<_, i32>(12)? != 0,
                    terms_gated: r.get::<_, i32>(13)? != 0,
                    trust_json: r.get(14)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| OmogError::NotFound(format!("variant '{variant_id}'")))
    }

    /// Stage an agent download request. Safety invariant: terms_gated items NEVER auto-approve.
    pub fn stage_queue_request(
        &self,
        agent_id: &str,
        reason: &str,
        variant_id: &str,
        rig_vram_gb: f32,
        request_auto_approve: bool,
    ) -> Result<AgentQueueItem> {
        let variant = self.get_variant(variant_id)?;
        if request_auto_approve && variant.terms_gated {
            return Err(OmogError::TermsGated(variant.id));
        }
        let fits_rig = variant.est_vram_gb <= rig_vram_gb;
        let peer_health = if variant.seeds >= 10 {
            "healthy"
        } else if variant.seeds >= 3 {
            "moderate"
        } else {
            "rare"
        };
        let trust_level = if variant.has_pickle {
            "caution-pickle"
        } else if variant.terms_gated {
            "terms-gated"
        } else {
            "verified-meta"
        };
        let status = if request_auto_approve && !variant.terms_gated && !variant.has_pickle && fits_rig {
            "auto_approved"
        } else {
            "pending"
        };
        let item = AgentQueueItem {
            req_id: format!("req-{}", &Uuid::new_v4().simple().to_string()[..10]),
            agent_id: agent_id.to_string(),
            reason: reason.to_string(),
            variant_id: variant.id,
            fits_rig,
            peer_health: peer_health.to_string(),
            trust_level: trust_level.to_string(),
            terms_gated: variant.terms_gated,
            has_pickle: variant.has_pickle,
            status: status.to_string(),
            created_ts: Utc::now().to_rfc3339(),
        };
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            r#"INSERT INTO agent_queue
               (req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level, terms_gated, has_pickle, status, created_ts)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"#,
            params![
                item.req_id, item.agent_id, item.reason, item.variant_id,
                i32::from(item.fits_rig), item.peer_health, item.trust_level,
                i32::from(item.terms_gated), i32::from(item.has_pickle),
                item.status, item.created_ts
            ],
        )?;
        Ok(item)
    }

    pub fn list_queue(&self) -> Result<Vec<AgentQueueItem>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT req_id, agent_id, reason, variant_id, fits_rig, peer_health, trust_level, terms_gated, has_pickle, status, created_ts FROM agent_queue ORDER BY created_ts DESC",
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
                has_pickle: r.get::<_, i32>(8)? != 0,
                status: r.get(9)?,
                created_ts: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn set_queue_status(&self, req_id: &str, new_status: &str) -> Result<AgentQueueItem> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let changed = conn.execute(
            "UPDATE agent_queue SET status = ?1 WHERE req_id = ?2",
            params![new_status, req_id],
        )?;
        if changed == 0 {
            return Err(OmogError::NotFound(format!("queue request '{req_id}'")));
        }
        drop(conn);
        self.list_queue()?
            .into_iter()
            .find(|q| q.req_id == req_id)
            .ok_or_else(|| OmogError::NotFound(format!("queue request '{req_id}'")))
    }

    pub fn list_transfers(&self) -> Result<Vec<TransferRecord>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, variant_id, stage, target_tier, progress_bytes, total_bytes, uploaded_bytes_total, ratio, seed_rule_id, updated_ts FROM transfers ORDER BY updated_ts DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TransferRecord {
                id: r.get(0)?,
                variant_id: r.get(1)?,
                stage: r.get(2)?,
                target_tier: r.get(3)?,
                progress_bytes: r.get::<_, i64>(4)? as u64,
                total_bytes: r.get::<_, i64>(5)? as u64,
                uploaded_bytes_total: r.get::<_, i64>(6)? as u64,
                ratio: r.get(7)?,
                seed_rule_id: r.get(8)?,
                updated_ts: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_seed_rules(&self) -> Result<Vec<SeedRule>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, name, rare_seed_threshold, max_ratio, nvme_quota_gb, enabled FROM seed_rules ORDER BY id ASC",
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
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn upsert_library_entry(&self, entry: &LibraryEntry) -> Result<()> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute(
            r#"INSERT INTO library_entries
               (id, asset_type, category, dest_path, verified_sha256, header_check, ready_for_json, seeding_active, added_ts)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
               ON CONFLICT(dest_path) DO UPDATE SET
                 verified_sha256=excluded.verified_sha256, header_check=excluded.header_check, seeding_active=excluded.seeding_active"#,
            params![
                entry.id, entry.asset_type, entry.category, entry.dest_path,
                entry.verified_sha256, entry.header_check, entry.ready_for_json,
                i32::from(entry.seeding_active), entry.added_ts
            ],
        )?;
        Ok(())
    }

    pub fn list_library(&self, asset_type: Option<&str>) -> Result<Vec<LibraryEntry>> {
        let conn = self.conn.lock().expect("db lock poisoned");
        let mut stmt = conn.prepare(
            "SELECT id, asset_type, category, dest_path, verified_sha256, header_check, ready_for_json, seeding_active, added_ts FROM library_entries ORDER BY added_ts DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(LibraryEntry {
                id: r.get(0)?,
                asset_type: r.get(1)?,
                category: r.get(2)?,
                dest_path: r.get(3)?,
                verified_sha256: r.get(4)?,
                header_check: r.get(5)?,
                ready_for_json: r.get(6)?,
                seeding_active: r.get::<_, i32>(7)? != 0,
                added_ts: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let entry = row?;
            if let Some(at) = asset_type
                && at != "all"
                && entry.asset_type != at
            {
                continue;
            }
            out.push(entry);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_variants_by_infohash_v1_and_blocks_terms_gated_auto_approve() {
        let db = Database::open_in_memory().unwrap();
        let item = CatalogItem {
            id: "unsloth/qwen3-32b".into(),
            asset_type: "weight".into(),
            org: "unsloth".into(),
            name: "Qwen3-32B-GGUF".into(),
            family: "Qwen3".into(),
            summary: "Open-weight 32B model".into(),
            license: "Apache-2.0".into(),
            tags_json: r#"["gguf","llm"]"#.into(),
            source_adapter: "nostrface".into(),
            release_ts: "2026-12-19T00:00:00Z".into(),
            min_vram_gb: 22.0,
        };
        db.upsert_catalog_item(&item).unwrap();

        let v1 = VariantRecord {
            id: "var-a".into(),
            item_id: item.id.clone(),
            infohash_v1: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            infohash_v2: None,
            quant_label: Some("Q4_K_M".into()),
            files_json: r#"["Qwen3-32B-Q4_K_M.gguf"]"#.into(),
            size_bytes: 19_000_000_000,
            est_vram_gb: 21.3,
            est_kv_gb_per_8k: 1.1,
            magnet_uri: "magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            seeds: 8,
            leechers: 2,
            has_pickle: false,
            terms_gated: true,
            trust_json: r#"{"signed":true}"#.into(),
        };
        let id1 = db.upsert_variant(&v1).unwrap();

        let mut v2 = v1.clone();
        v2.id = "var-b".into();
        v2.seeds = 14;
        let id2 = db.upsert_variant(&v2).unwrap();
        assert_eq!(id1, id2);
        assert_eq!(db.get_variant(&id1).unwrap().seeds, 14);

        // terms_gated must NEVER auto-approve
        let err = db.stage_queue_request("mimir", "test", &id1, 110.0, true).unwrap_err();
        assert_eq!(err.exit_code(), crate::error::exit_code::TERMS_GATED);

        // staging as pending for human approval succeeds
        let req = db.stage_queue_request("mimir", "test", &id1, 110.0, false).unwrap();
        assert_eq!(req.status, "pending");
        assert!(req.terms_gated);
    }
}
