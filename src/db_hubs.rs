use super::*;
use crate::adapters::CatalogBundle;
use serde_json::Value;

fn list(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn add(v: &mut Vec<String>, s: String) {
    if !v.contains(&s) {
        v.push(s);
    }
}

fn encode(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

fn is_new_hub(h: &str) -> bool {
    matches!(h, "pirateface" | "modelscope")
}

fn hubs(source: &str, badges: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !source.is_empty() {
        out.push(source.to_string());
    }
    for b in list(badges) {
        if let Some(h) = b.strip_prefix("hub:") {
            add(&mut out, h.to_string());
        }
    }
    out
}

fn find_swarm(conn: &Connection, v: &VariantRecord) -> Result<Option<(String, String)>> {
    for (col, hash) in [("infohash_v1", &v.infohash_v1), ("infohash_v2", &v.infohash_v2)] {
        if let Some(h) = hash.as_deref().filter(|h| !h.is_empty()) {
            let sql = format!("SELECT id, item_id FROM variants WHERE lower({col}) = lower(?1) LIMIT 1");
            let found = conn
                .query_row(&sql, params![h], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
    }
    Ok(None)
}

fn item_sources(conn: &Connection, id: &str) -> Result<Option<(String, String, String)>> {
    Ok(conn
        .query_row(
            "SELECT source_adapter, badges_json, vetting_status FROM catalog_items WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

fn merge_hub_badges(target: &mut Vec<String>, all: Vec<String>) {
    target.retain(|b| !b.starts_with("hub:"));
    for h in all {
        add(target, format!("hub:{h}"));
    }
}

fn record_page(conn: &Connection, variant_id: &str, hub: &str, incoming: &VariantRecord) -> Result<()> {
    let raw: String = conn.query_row(
        "SELECT trust_json FROM variants WHERE id = ?1",
        params![variant_id],
        |r| r.get(0),
    )?;
    let mut trust: Value = serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({}));
    if !trust.is_object() {
        trust = serde_json::json!({});
    }
    let inc: Value = serde_json::from_str(&incoming.trust_json).unwrap_or(Value::Null);
    if let Some(page) = inc.get("page_url").and_then(Value::as_str) {
        if !trust.get("source_pages").is_some_and(Value::is_object) {
            trust["source_pages"] = serde_json::json!({});
        }
        trust["source_pages"][hub] = Value::String(page.to_string());
    }
    if hub == "pirateface"
        && let Some(t) = inc.get("torrent_url").and_then(Value::as_str)
    {
        trust["pirateface_torrent_url"] = Value::String(t.to_string());
    }
    conn.execute(
        "UPDATE variants SET trust_json = ?2 WHERE id = ?1",
        params![variant_id, trust.to_string()],
    )?;
    Ok(())
}

/// Keeps Pirate Face / ModelScope attribution when an existing hub refreshes the same item.
pub(super) fn preserve_on_existing_upsert(conn: &Connection, item: &CatalogItem) -> Result<Option<CatalogItem>> {
    let Some((source, badges, vetting)) = item_sources(conn, &item.id)? else {
        return Ok(None);
    };
    let old = hubs(&source, &badges);
    if !old.iter().any(|h| is_new_hub(h)) {
        return Ok(None);
    }
    let mut updated = item.clone();
    let mut all = hubs(&item.source_adapter, &item.badges_json);
    for h in old {
        add(&mut all, h);
    }
    let mut b = list(&item.badges_json);
    merge_hub_badges(&mut b, all);
    updated.badges_json = encode(&b);
    if vetting == "quarantined" {
        updated.vetting_status = vetting;
    }
    Ok(Some(updated))
}

/// If an existing hub later reports a swarm first stored by Pirate Face under another
/// repository name, attach it to that existing item instead of creating an empty row.
pub(super) fn redirect_existing_bundle(conn: &Connection, b: &CatalogBundle) -> Result<Option<String>> {
    if b.variants.is_empty() || item_sources(conn, &b.item.id)?.is_some() {
        return Ok(None);
    }
    let mut target: Option<String> = None;
    for v in &b.variants {
        let Some((_, item)) = find_swarm(conn, v)? else { return Ok(None) };
        if target.as_ref().is_some_and(|t| t != &item) {
            return Ok(None);
        }
        target = Some(item);
    }
    let Some(target) = target else { return Ok(None) };
    let Some((source, badges, _)) = item_sources(conn, &target)? else { return Ok(None) };
    if hubs(&source, &badges).iter().any(|h| is_new_hub(h)) {
        Ok(Some(target))
    } else {
        Ok(None)
    }
}

pub(super) fn attach_existing_hub(conn: &Connection, target: &str, b: &CatalogBundle) -> Result<usize> {
    annotate(conn, target, &b.item.source_adapter)?;
    let mut merged = 0;
    for v in &b.variants {
        if let Some((id, _)) = find_swarm(conn, v)? {
            merge_variant(conn, &id, v)?;
            merged += 1;
        }
    }
    Ok(merged)
}

fn annotate(conn: &Connection, target: &str, hub: &str) -> Result<()> {
    if let Some((source, badges, _)) = item_sources(conn, target)? {
        let mut all = hubs(&source, &badges);
        add(&mut all, hub.to_string());
        let mut b = list(&badges);
        merge_hub_badges(&mut b, all);
        conn.execute(
            "UPDATE catalog_items SET badges_json = ?2 WHERE id = ?1",
            params![target, encode(&b)],
        )?;
    }
    Ok(())
}

fn merge_variant(conn: &Connection, id: &str, v: &VariantRecord) -> Result<()> {
    conn.execute(
        r#"UPDATE variants SET
            seeds = MAX(seeds, ?2),
            leechers = MAX(leechers, ?3),
            infohash_v1 = COALESCE(infohash_v1, ?4),
            infohash_v2 = COALESCE(infohash_v2, ?5),
            packing_version = COALESCE(packing_version, ?6),
            size_bytes = CASE WHEN size_bytes = 0 THEN ?7 ELSE size_bytes END,
            has_pickle = MAX(has_pickle, ?8),
            terms_gated = MAX(terms_gated, ?9)
           WHERE id = ?1"#,
        params![
            id,
            v.seeds,
            v.leechers,
            v.infohash_v1,
            v.infohash_v2,
            v.packing_version,
            v.size_bytes as i64,
            v.has_pickle as i32,
            v.terms_gated as i32
        ],
    )?;
    Ok(())
}

/// Preserve recorded source pages when the original hub rewrites its own variant.
pub(super) fn preserve_variant_pages(conn: &Connection, v: &VariantRecord) -> Result<Option<VariantRecord>> {
    let old: Option<String> = conn
        .query_row("SELECT trust_json FROM variants WHERE id = ?1", params![v.id], |r| r.get(0))
        .optional()?;
    let Some(old) = old else { return Ok(None) };
    if !old.contains("\"source_pages\"") {
        return Ok(None);
    }
    let old: Value = serde_json::from_str(&old).unwrap_or(Value::Null);
    let mut trust: Value = serde_json::from_str(&v.trust_json).unwrap_or_else(|_| serde_json::json!({}));
    if !trust.is_object() {
        trust = serde_json::json!({});
    }
    let mut pages = old.get("source_pages").cloned().unwrap_or_else(|| serde_json::json!({}));
    if let (Some(dst), Some(src)) = (
        pages.as_object_mut(),
        trust.get("source_pages").and_then(Value::as_object),
    ) {
        for (k, val) in src {
            dst.insert(k.clone(), val.clone());
        }
    }
    trust["source_pages"] = pages;
    if trust.get("pirateface_torrent_url").is_none()
        && let Some(t) = old.get("pirateface_torrent_url")
    {
        trust["pirateface_torrent_url"] = t.clone();
    }
    let mut updated = v.clone();
    updated.trust_json = trust.to_string();
    Ok(Some(updated))
}

impl Database {
    /// Stores Pirate Face and ModelScope results without overwriting existing hub metadata
    /// or creating duplicate rows for a swarm already known by infohash.
    pub fn merge_additional_hub_bundles(&self, bundles: &[CatalogBundle]) -> Result<(usize, usize)> {
        let conn = self.conn.lock().expect("db lock poisoned");
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let run = (|| -> Result<(usize, usize)> {
            let mut merged = 0usize;
            for b in bundles {
                let hub = b.item.source_adapter.as_str();
                let mut swarm_target = None;
                for v in &b.variants {
                    if let Some((_, item)) = find_swarm(&conn, v)? {
                        swarm_target = Some(item);
                        break;
                    }
                }
                let same_repo: Option<String> = conn
                    .query_row(
                        "SELECT id FROM catalog_items WHERE id = ?1 OR lower(id) = lower(?1)
                         ORDER BY CASE WHEN id = ?1 THEN 0 ELSE 1 END LIMIT 1",
                        params![b.item.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let target = swarm_target.or(same_repo);
                let Some(target) = target else {
                    Self::upsert_catalog_item_conn(&conn, &b.item)?;
                    for v in &b.variants {
                        if Self::upsert_variant_conn(&conn, v)? {
                            merged += 1;
                        }
                        record_page(&conn, &v.id, hub, v)?;
                    }
                    continue;
                };

                annotate(&conn, &target, hub)?;
                let mut downgrade = false;
                for original in &b.variants {
                    let mut v = original.clone();
                    if let Some((id, _)) = find_swarm(&conn, &v)? {
                        merge_variant(&conn, &id, &v)?;
                        record_page(&conn, &id, hub, &v)?;
                        merged += 1;
                    } else {
                        v.item_id = target.clone();
                        let exists: bool = conn.query_row(
                            "SELECT EXISTS(SELECT 1 FROM variants WHERE id = ?1)",
                            params![v.id],
                            |r| r.get(0),
                        )?;
                        if exists {
                            // Refreshing the same HTTP repository must retain accepted terms.
                            conn.execute(
                                "UPDATE variants SET size_bytes = ?2, has_pickle = ?3,
                                 terms_gated = MAX(terms_gated, ?4) WHERE id = ?1",
                                params![v.id, v.size_bytes as i64, v.has_pickle as i32, v.terms_gated as i32],
                            )?;
                        } else {
                            Self::upsert_variant_conn(&conn, &v)?;
                            if v.has_pickle || v.terms_gated {
                                downgrade = true;
                            }
                        }
                        record_page(&conn, &v.id, hub, &v)?;
                    }
                }
                conn.execute(
                    "UPDATE catalog_items SET seeders = MAX(seeders, ?2),
                     vetting_status = CASE
                        WHEN vetting_status = 'quarantined' THEN vetting_status
                        WHEN ?3 THEN 'unvetted'
                        ELSE vetting_status END
                     WHERE id = ?1",
                    params![target, b.item.seeders, downgrade as i32],
                )?;
                if let Some((source, _, vetting)) = item_sources(&conn, &target)?
                    && source == hub
                    && vetting != "quarantined"
                {
                    // Keep the originating adapter's own listing metadata current.
                    let mut item = b.item.clone();
                    item.id = target.clone();
                    if let Some((_, badges, _)) = item_sources(&conn, &target)? {
                        let mut all = hubs(hub, &badges);
                        for h in hubs(hub, &item.badges_json) {
                            add(&mut all, h);
                        }
                        let mut bs = list(&item.badges_json);
                        merge_hub_badges(&mut bs, all);
                        item.badges_json = encode(&bs);
                    }
                    item.seeders = conn.query_row(
                        "SELECT seeders FROM catalog_items WHERE id = ?1",
                        params![target],
                        |r| r.get(0),
                    )?;
                    Self::upsert_catalog_item_conn(&conn, &item)?;
                }
            }
            Ok((bundles.len(), merged))
        })();
        match run {
            Ok(v) => {
                conn.execute_batch("COMMIT;")?;
                Ok(v)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }
}
