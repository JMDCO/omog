
//! Omog v2 pre-seed vetting hook and outgoing "unvetted" stamping.
//!
//! Before Omog seeds any local path that is not already a vetted Library item
//! (same path, unchanged content fingerprint = size + mtime + recorded SHA256):
//!   * vetting ON  -> run the existing 5-check vetting pipeline first; on failure the
//!     item is blocked and quarantined; on success it is promoted to
//!     "vetted" and seeded.
//!   * vetting OFF -> seeding is allowed, but the item is stamped
//!     "vetting_status": "unvetted" in omog-meta.json and in the generated
//!     .torrent metadata (comment + "created by"), and the outgoing client
//!     identity is "Omog <version> (unvetted)".
//!
//! The mandatory malicious-code scan (DESIGN-SPEC v2 section 11.1) is never bypassed for
//! incoming downloads; this module only governs user-initiated seeding of local paths.

use crate::config::OmogConfig;
use crate::db::{Database, LibraryEntry};
use crate::engine::{SeedLocalRequest, TorrentEngine};
use crate::error::{OmogError, Result};
use crate::promote::{OmogMetaFile, OmogMetaV1, OmogMetaVerification, SIDECAR_FILENAME, read_sidecar_meta};
use crate::verify::{QuarantineReport, sha256_file, verify_path_for_transfer};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const STATUS_VETTED: &str = "vetted";
pub const STATUS_UNVETTED: &str = "unvetted";
pub const STATUS_QUARANTINED: &str = "quarantined";
/// Defensive alias: no code path writes `held`, but a held item must never be seeded.
pub const STATUS_HELD: &str = "held";

/// Outgoing BitTorrent client identity (BEP 10 extended handshake "v" string,
/// HTTP tracker User-Agent). See librqbit notes on outgoing_client_identity().
pub fn outgoing_client_identity(unvetted: bool) -> String {
    if unvetted {
        format!("Omog {} (unvetted)", env!("CARGO_PKG_VERSION"))
    } else {
        format!("Omog {}", env!("CARGO_PKG_VERSION"))
    }
}

/// Session-level identity for a librqbit session. librqbit 9.1 fixes the identity per
/// Session (SessionOptions::client_name_and_version), so when vetting is OFF every
/// outgoing handshake from this daemon is stamped "(unvetted)".
pub fn session_client_identity(vetting_enabled: bool) -> String {
    outgoing_client_identity(!vetting_enabled)
}

fn mtime_ns(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn collect(root: &Path, base: &Path, out: &mut Vec<(String, u64, u128)>) -> Result<()> {
    let meta = std::fs::symlink_metadata(root)?;
    if meta.file_type().is_symlink() {
        return Err(OmogError::UnsafePath {
            path: root.to_path_buf(),
            reason: "symlinks are forbidden".into(),
        });
    }
    if meta.is_file() {
        let rel = root.strip_prefix(base).unwrap_or(root).to_string_lossy().to_string();
        out.push((rel, meta.len(), mtime_ns(&meta)));
    } else if meta.is_dir() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(root)?.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            // The sidecar itself is written by Omog and must not change the fingerprint.
            if p.file_name().and_then(|n| n.to_str()) == Some(SIDECAR_FILENAME) {
                continue;
            }
            collect(&p, base, out)?;
        }
    }
    Ok(())
}

/// For vetted Library items without a stored fingerprint: true when the bytes on disk still
/// match the recorded SHA256 values (single file vs verified_sha256, or each file listed in
/// omog-meta.json). Returns false when there is nothing recorded to compare against.
fn recorded_content_matches(path: &Path, entry: &LibraryEntry) -> bool {
    if path.is_file() {
        if entry.verified_sha256.trim().is_empty() {
            return false;
        }
        return sha256_file(path)
            .map(|(sha, _)| sha.eq_ignore_ascii_case(entry.verified_sha256.trim()))
            .unwrap_or(false);
    }
    match read_sidecar_meta(path) {
        Ok(Some(meta)) if !meta.files.is_empty() => meta.files.iter().all(|f| {
            if f.sha256.trim().is_empty() {
                return false;
            }
            sha256_file(&path.join(&f.path))
                .map(|(sha, _)| sha.eq_ignore_ascii_case(f.sha256.trim()))
                .unwrap_or(false)
        }),
        _ => false,
    }
}

/// Content fingerprint of a path: SHA256 over sorted "relative path | size | mtime_ns",
/// plus the recorded content hash when known. Changes whenever a file is modified,
/// added, removed, or touched.
pub fn path_fingerprint(path: &Path, recorded_sha256: &str) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut files = Vec::new();
    let base = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
    collect(path, base, &mut files)?;
    files.sort();
    let mut h = Sha256::new();
    for (rel, size, mt) in files {
        h.update(format!("{rel}|{size}|{mt}\n").as_bytes());
    }
    h.update(recorded_sha256.as_bytes());
    Ok(hex::encode(h.finalize()))
}

fn sidecar_dir(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
    }
}

/// Writes / updates omog-meta.json next to (or inside) the item with the given vetting status.
/// Existing sidecars keep their other fields; a minimal sidecar is created when none exists.
pub fn stamp_sidecar(path: &Path, entry: &LibraryEntry, status: &str) -> Result<PathBuf> {
    let dir = sidecar_dir(path);
    let meta_path = dir.join(SIDECAR_FILENAME);
    let now = Utc::now().to_rfc3339();
    let quarantine_result = match status {
        STATUS_VETTED => "passed",
        STATUS_UNVETTED => "skipped_unvetted",
        _ => "failed",
    };
    let mut meta = match read_sidecar_meta(&dir) {
        Ok(Some(m)) => m,
        _ => {
            let (sha, size) = if path.is_file() {
                sha256_file(path).unwrap_or_else(|_| (String::new(), 0))
            } else {
                (entry.verified_sha256.clone(), 0)
            };
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            OmogMetaV1 {
                schema: "omog_meta_v1".into(),
                item_type: entry.item_type.clone(),
                slug: name.clone(),
                category: entry.category.clone(),
                repo_id: String::new(),
                version: String::new(),
                license: String::new(),
                files: vec![OmogMetaFile {
                    path: name,
                    size_bytes: size,
                    sha256: sha,
                    sha256_source: "local".into(),
                }],
                verification: OmogMetaVerification {
                    sha256_verified: status == STATUS_VETTED,
                    vetting_status: status.into(),
                    quarantine_result: quarantine_result.into(),
                    verified_at: now.clone(),
                },
                promoted_from: "library-seed".into(),
                promoted_at: now.clone(),
            }
        }
    };
    meta.verification.vetting_status = status.into();
    meta.verification.quarantine_result = quarantine_result.into();
    if status == STATUS_UNVETTED {
        meta.verification.sha256_verified = false;
    }
    // Serialize through a JSON value so the top-level "vetting_status" stamp is present too.
    let mut v = serde_json::to_value(&meta)?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("vetting_status".into(), serde_json::Value::String(status.into()));
    }
    let tmp = dir.join(format!("{SIDECAR_FILENAME}.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(&v)?)?;
    std::fs::rename(&tmp, &meta_path)?;
    Ok(meta_path)
}

fn bencode_str(s: &str) -> Vec<u8> {
    let mut v = format!("{}:", s.len()).into_bytes();
    v.extend_from_slice(s.as_bytes());
    v
}

/// Inserts top-level .torrent metadata keys (kept in sorted key order, outside the
/// "info" dict so the infohash is unchanged). Existing keys with the same name are replaced.
pub fn stamp_torrent_metadata(torrent: &[u8], fields: &[(&str, &str)]) -> Result<Vec<u8>> {
    if torrent.first() != Some(&b'd') {
        return Err(OmogError::InvalidArg("not a bencoded torrent (missing dict)".into()));
    }
    // Parse top-level key/value spans (values skipped structurally).
    fn skip_value(b: &[u8], mut i: usize) -> Result<usize> {
        match b.get(i) {
            Some(b'i') => {
                let end = b[i..].iter().position(|c| *c == b'e').ok_or_else(|| OmogError::InvalidArg("bad int".into()))?;
                Ok(i + end + 1)
            }
            Some(b'l') | Some(b'd') => {
                i += 1;
                while b.get(i) != Some(&b'e') {
                    if i >= b.len() {
                        return Err(OmogError::InvalidArg("truncated bencode".into()));
                    }
                    i = skip_value(b, i)?;
                }
                Ok(i + 1)
            }
            Some(c) if c.is_ascii_digit() => {
                let colon = b[i..].iter().position(|c| *c == b':').ok_or_else(|| OmogError::InvalidArg("bad string".into()))? + i;
                let len: usize = std::str::from_utf8(&b[i..colon])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| OmogError::InvalidArg("bad string length".into()))?;
                Ok(colon + 1 + len)
            }
            _ => Err(OmogError::InvalidArg("bad bencode".into())),
        }
    }
    let mut items: Vec<(String, Vec<u8>)> = Vec::new();
    let mut i = 1;
    while torrent.get(i) != Some(&b'e') {
        let colon = torrent[i..].iter().position(|c| *c == b':').ok_or_else(|| OmogError::InvalidArg("bad key".into()))? + i;
        let len: usize = std::str::from_utf8(&torrent[i..colon]).ok().and_then(|s| s.parse().ok()).ok_or_else(|| OmogError::InvalidArg("bad key length".into()))?;
        let key = String::from_utf8_lossy(&torrent[colon + 1..colon + 1 + len]).to_string();
        let vstart = colon + 1 + len;
        let vend = skip_value(torrent, vstart)?;
        items.push((key, torrent[vstart..vend].to_vec()));
        i = vend;
        if i > torrent.len() {
            return Err(OmogError::InvalidArg("truncated torrent".into()));
        }
    }
    for (k, v) in fields {
        items.retain(|(ek, _)| ek != k);
        items.push((k.to_string(), bencode_str(v)));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = vec![b'd'];
    for (k, v) in items {
        out.extend(bencode_str(&k));
        out.extend(v);
    }
    out.push(b'e');
    Ok(out)
}

fn percent_encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

/// Builds a standard BitTorrent magnet URI with display name and tracker announce URLs.
pub fn build_magnet_uri(infohash_hex: &str, display_name: &str, trackers: &[String]) -> String {
    let mut uri = format!("magnet:?xt=urn:btih:{infohash_hex}");
    if !display_name.is_empty() {
        uri.push_str("&dn=");
        uri.push_str(&percent_encode_uri_component(display_name));
    }
    for tr in trackers {
        let t = tr.trim();
        if !t.is_empty() {
            uri.push_str("&tr=");
            uri.push_str(&percent_encode_uri_component(t));
        }
    }
    uri
}

/// Generates a .torrent for a local path using librqbit's creator (local disk reads only),
/// embedding configured announce trackers and returning (torrent_bytes, magnet_uri).
pub async fn generate_torrent(path: &Path, trackers: &[String]) -> Result<(Vec<u8>, String)> {
    let clean_trackers: Vec<String> = trackers
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let opts = librqbit::CreateTorrentOptions {
        name: None,
        trackers: clean_trackers.clone(),
        piece_length: None,
    };
    let created = librqbit::create_torrent(
        path,
        opts,
        &librqbit::spawn_utils::BlockingSpawner::new(1),
    )
    .await
    .map_err(|e| OmogError::Engine(format!("create_torrent failed: {e}")))?;
    let infohash_hex = hex::encode(created.info_hash().0);
    let display_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let magnet_uri = build_magnet_uri(&infohash_hex, &display_name, &clean_trackers);
    let bytes = created
        .as_bytes()
        .map_err(|e| OmogError::Engine(format!("serialize torrent failed: {e}")))?;
    Ok((bytes.to_vec(), magnet_uri))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedOutcome {
    pub id: String,
    /// seeding | quarantined
    pub status: String,
    pub vetting_status: String,
    /// already_vetted | vetted_now | unvetted_stamped | blocked_quarantined | blocked_held
    pub vetting_action: String,
    pub seeding_active: bool,
    pub client_identity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub torrent_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub magnet_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quarantine_report: Option<QuarantineReport>,
    pub message: String,
}

/// Pre-seed auto-vetting hook + seeding.
pub async fn seed_library_item(
    cfg: &OmogConfig,
    db: &Database,
    engine: &dyn TorrentEngine,
    id: &str,
) -> Result<SeedOutcome> {
    let entry = db.get_library_entry(id)?;
    let path = PathBuf::from(&entry.dest_path);

    if entry.vetting_status == STATUS_QUARANTINED || entry.vetting_status == STATUS_HELD {
        return Ok(SeedOutcome {
            id: entry.id.clone(),
            status: "quarantined".into(),
            vetting_status: STATUS_QUARANTINED.into(),
            vetting_action: "blocked_held".into(),
            seeding_active: false,
            client_identity: outgoing_client_identity(false),
            engine_id: None,
            torrent_path: None,
            magnet_uri: None,
            meta_path: None,
            quarantine_report: entry.quarantine_report.clone(),
            message: "Item is held in quarantine and cannot be seeded.".into(),
        });
    }
    if !path.exists() {
        return Err(OmogError::NotFound(format!("library path '{}' does not exist", path.display())));
    }

    let fingerprint = path_fingerprint(&path, &entry.verified_sha256)?;
    let stored = db.get_library_seed_fingerprint(id)?;
    let already_vetted = entry.vetting_status == STATUS_VETTED
        && match stored.as_deref() {
            Some(fp) => fp == fingerprint,
            // No fingerprint recorded yet (item promoted before v2): compare content hashes.
            None => recorded_content_matches(&path, &entry),
        };

    let status: String;
    let action: &str;
    let mut meta_path: Option<String> = None;

    if already_vetted {
        action = "already_vetted";
        status = STATUS_VETTED.into();
    } else if cfg.vetting_enabled {
        let report = verify_path_for_transfer(&path, &entry.item_type, None, &entry.id)?;
        if !report.passed {
            if let Some(qr) = &report.quarantine_report {
                db.upsert_quarantine_report(qr)?;
            }
            db.set_library_vetting(id, STATUS_QUARANTINED, false)?;
            return Ok(SeedOutcome {
                id: entry.id.clone(),
                status: "quarantined".into(),
                vetting_status: STATUS_QUARANTINED.into(),
                vetting_action: "blocked_quarantined".into(),
                seeding_active: false,
                client_identity: outgoing_client_identity(false),
                engine_id: None,
                torrent_path: None,
                magnet_uri: None,
                meta_path: None,
                quarantine_report: report.quarantine_report.clone(),
                message: "Pre-seed vetting failed; item blocked and quarantined.".into(),
            });
        }
        status = STATUS_VETTED.into();
        action = "vetted_now";
    } else {
        status = STATUS_UNVETTED.into();
        action = "unvetted_stamped";
        let mp = stamp_sidecar(&path, &entry, STATUS_UNVETTED)?;
        meta_path = Some(mp.to_string_lossy().to_string());
    }

    let unvetted = status == STATUS_UNVETTED;
    let client_identity = outgoing_client_identity(unvetted);

    // Build the .torrent (local hashing only) and stamp unvetted metadata when applicable.
    let active_trackers = cfg.active_trackers();
    let (mut torrent, magnet_uri) = generate_torrent(&path, &active_trackers).await?;
    if unvetted {
        torrent = stamp_torrent_metadata(
            &torrent,
            &[
                ("comment", &format!("vetting_status=unvetted; seeded by {client_identity}")),
                ("created by", &client_identity),
            ],
        )?;
    } else {
        torrent = stamp_torrent_metadata(&torrent, &[("created by", &client_identity)])?;
    }
    let tdir = cfg.state_dir.join("torrents");
    std::fs::create_dir_all(&tdir)?;
    let safe_id: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let tpath = tdir.join(format!("{safe_id}.torrent"));
    std::fs::write(&tpath, &torrent)?;

    let snap = engine
        .seed_local(SeedLocalRequest {
            library_id: entry.id.clone(),
            path: path.clone(),
            torrent_bytes: torrent,
            unvetted,
            client_name: client_identity.clone(),
        })
        .await?;

    let tpath_str = tpath.to_string_lossy().to_string();
    db.set_library_vetting(id, &status, true)?;
    db.set_library_seed_state(id, Some(&snap.id), Some(&fingerprint))?;
    db.set_library_torrent_info(id, Some(&tpath_str), Some(&magnet_uri))?;

    Ok(SeedOutcome {
        id: entry.id.clone(),
        status: "seeding".into(),
        vetting_status: status,
        vetting_action: action.into(),
        seeding_active: true,
        client_identity,
        engine_id: Some(snap.id),
        torrent_path: Some(tpath_str),
        magnet_uri: Some(magnet_uri),
        meta_path,
        quarantine_report: None,
        message: match action {
            "already_vetted" => "Seeding vetted Library item.".into(),
            "vetted_now" => "Pre-seed vetting passed; item promoted to vetted and seeding.".into(),
            _ => "Vetting is OFF: seeding as unvetted; stamped unvetted in omog-meta.json and .torrent metadata.".into(),
        },
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopSeedOutcome {
    pub id: String,
    pub status: String,
    pub seeding_active: bool,
    pub vetting_status: String,
}

pub async fn stop_seeding_library_item(
    db: &Database,
    engine: &dyn TorrentEngine,
    id: &str,
) -> Result<StopSeedOutcome> {
    let entry = db.get_library_entry(id)?;
    if let Some(engine_id) = db.get_library_seed_engine_id(id)? {
        // Stop uploading without deleting any local files.
        let _ = engine.remove(&engine_id, false).await;
    }
    db.set_library_vetting(id, &entry.vetting_status, false)?;
    db.set_library_seed_state(id, None, None)?;
    Ok(StopSeedOutcome {
        id: entry.id.clone(),
        status: "not_seeding".into(),
        seeding_active: false,
        vetting_status: entry.vetting_status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn generated_torrent_and_magnet_embed_all_nine_default_trackers_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("model.gguf");
        std::fs::write(&file, vec![7u8; 64 * 1024]).unwrap();

        let trackers = crate::config::OmogConfig::default().active_trackers();
        assert_eq!(trackers.len(), 9);
        let (bytes, magnet) = generate_torrent(&file, &trackers).await.unwrap();
        let text = String::from_utf8_lossy(&bytes);

        let mut last_torrent = 0usize;
        let mut last_magnet = 0usize;
        for (i, tr) in trackers.iter().enumerate() {
            let pos = text.find(tr.as_str()).unwrap_or_else(|| panic!(".torrent missing {tr}"));
            if i > 0 {
                assert!(pos > last_torrent, ".torrent tracker order wrong at {tr}");
            }
            last_torrent = pos;

            let enc = format!("tr={}", percent_encode_uri_component(tr));
            let mpos = magnet.find(&enc).unwrap_or_else(|| panic!("magnet missing {tr}"));
            if i > 0 {
                assert!(mpos > last_magnet, "magnet tracker order wrong at {tr}");
            }
            last_magnet = mpos;
        }
        for hub in [
            "udp://tracker.openface.co:6969/announce",
            "udp://tracker.nostrface.co:6969/announce",
            "udp://tracker.pirateface.co:6969/announce",
        ] {
            assert!(trackers[..3].contains(&hub.to_string()));
        }
    }
}
