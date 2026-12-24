use crate::config::OmogConfig;
use crate::error::{OmogError, Result};
use crate::verify::{
    QuarantineReport, check_case_collisions, open_nofollow, sha256_file, validate_relative_path,
    verify_path_for_transfer,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

pub const SIDECAR_FILENAME: &str = "omog-meta.json";
pub const LEGACY_SIDECAR_FILENAME: &str = ".torrent-meta.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmogMetaFile {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub sha256_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmogMetaVerification {
    pub sha256_verified: bool,
    pub vetting_status: String, // "vetted" | "unvetted" | "quarantined"
    pub quarantine_result: String, // "passed" | "failed" | "skipped_unvetted"
    pub verified_at: String,
}

/// Unified `omog-meta.json` sidecar (schema `omog_meta_v1`), used for models, datasets, and tools.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmogMetaV1 {
    pub schema: String,
    pub item_type: String,
    pub slug: String,
    pub category: String,
    pub repo_id: String,
    pub version: String,
    pub license: String,
    pub files: Vec<OmogMetaFile>,
    pub verification: OmogMetaVerification,
    pub promoted_from: String,
    pub promoted_at: String,
}

/// Reads `omog-meta.json`, accepting `.torrent-meta.json` as a legacy read alias.
pub fn read_sidecar_meta(dir: &Path) -> Result<Option<OmogMetaV1>> {
    let primary = dir.join(SIDECAR_FILENAME);
    let legacy = dir.join(LEGACY_SIDECAR_FILENAME);
    let path = if primary.exists() {
        primary
    } else if legacy.exists() {
        legacy
    } else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(path)?;
    let parsed: OmogMetaV1 = serde_json::from_str(&text)?;
    Ok(Some(parsed))
}

#[derive(Debug, Clone)]
pub struct PromoteRequest {
    pub transfer_id: String,
    pub staging_path: PathBuf,
    pub item_type: String, // "model" | "dataset" | "tool"
    pub slug: String,
    pub category: String,
    pub repo_id: String,
    pub version: String,
    pub license: String,
    pub folder_name: String,
    pub expected_sha256: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PromotionOutcome {
    Promoted {
        dest_dir: PathBuf,
        vetting_status: String,
        meta_path: PathBuf,
        file_count: usize,
    },
    Quarantined {
        report: QuarantineReport,
    },
}

fn collect_relative_files(root: &Path, base: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let meta = std::fs::symlink_metadata(root)?;
    if meta.file_type().is_symlink() {
        return Err(OmogError::UnsafePath {
            path: root.to_path_buf(),
            reason: "symlinks are forbidden".into(),
        });
    }
    if meta.is_file() {
        let rel = if root == base {
            PathBuf::from(root.file_name().ok_or_else(|| OmogError::UnsafePath {
                path: root.to_path_buf(),
                reason: "file has no filename".into(),
            })?)
        } else {
            root.strip_prefix(base)
                .map_err(|_| OmogError::UnsafePath {
                    path: root.to_path_buf(),
                    reason: "failed to compute relative path".into(),
                })?
                .to_path_buf()
        };
        out.push((root.to_path_buf(), rel));
    } else if meta.is_dir() {
        for entry in std::fs::read_dir(root)? {
            collect_relative_files(&entry?.path(), base, out)?;
        }
    }
    Ok(())
}

fn same_filesystem(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        if let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return ma.dev() == mb.dev();
        }
    }
    false
}

/// Promotes a staged directory to the configured destination according to storage layout & vetting gate:
/// - If `cfg.vetting_enabled` is true (default): runs full 5-check vetting; on fail, returns `Quarantined`.
/// - If `cfg.vetting_enabled` is false (explicitly overridden): skips malicious-code scan, enforces path safety,
///   and unconditionally stamps `vetting_status = "unvetted"` in `omog-meta.json` and outcome.
/// - Supports Two-tier cross-FS (`ntfs3`-safe copy -> fsync -> re-hash -> atomic rename),
///   Single-Drive (intra-FS atomic rename), and No-Archive mode (stays in staging/verified).
pub fn promote_staged_item(cfg: &OmogConfig, req: &PromoteRequest) -> Result<PromotionOutcome> {
    let vetting_status: String;
    let quarantine_result: String;
    let meta_files: Vec<OmogMetaFile>;

    if cfg.vetting_enabled {
        let rep = verify_path_for_transfer(
            &req.staging_path,
            &req.item_type,
            req.expected_sha256.as_ref(),
            &req.transfer_id,
        )?;
        if !rep.passed {
            let qr = rep.quarantine_report.unwrap_or_else(|| {
                crate::verify::build_quarantine_report(
                    &req.transfer_id,
                    &req.staging_path.to_string_lossy(),
                    "quarantine_gate",
                    "critical",
                    &rep.errors.join("; "),
                )
            });
            return Ok(PromotionOutcome::Quarantined { report: qr });
        }
        vetting_status = "vetted".to_string();
        quarantine_result = "passed".to_string();
        meta_files = rep
            .files
            .into_iter()
            .map(|f| OmogMetaFile {
                path: f.relative_path,
                size_bytes: f.size_bytes,
                sha256: f.sha256,
                sha256_source: "self_computed".into(),
            })
            .collect();
    } else {
        // Vetting explicitly disabled: still enforce symlink & NTFS path safety, and flag as UNVETTED.
        let mut pairs = Vec::new();
        collect_relative_files(&req.staging_path, &req.staging_path, &mut pairs)?;
        let rels: Vec<PathBuf> = pairs.iter().map(|(_, r)| r.clone()).collect();
        check_case_collisions(&rels)?;
        let mut files = Vec::new();
        for (abs, rel) in pairs {
            validate_relative_path(&rel)?;
            let (sha, sz) = sha256_file(&abs)?;
            files.push(OmogMetaFile {
                path: rel.to_string_lossy().to_string(),
                size_bytes: sz,
                sha256: sha,
                sha256_source: "self_computed".into(),
            });
        }
        vetting_status = "unvetted".to_string();
        quarantine_result = "skipped_unvetted".to_string();
        meta_files = files;
    }

    // Determine target root based on storage layout & item_type
    let dest_root = if !cfg.archive_enabled {
        cfg.staging_dir
            .parent()
            .unwrap_or(&cfg.staging_dir)
            .join("verified")
    } else if req.item_type == "tool" {
        cfg.effective_tools_dir()
    } else if req.item_type == "dataset" {
        // Separate Datasets folder when enabled, else the main Models library.
        cfg.effective_datasets_dir()
    } else {
        cfg.weights_library_dir.clone()
    };

    let category_dir = dest_root.join(&req.category);
    std::fs::create_dir_all(&category_dir)?;
    let final_dest = category_dir.join(&req.folder_name);
    if final_dest.exists() {
        return Err(OmogError::InvalidConfig(format!(
            "destination already exists: {}",
            final_dest.display()
        )));
    }

    let now = Utc::now().to_rfc3339();
    let meta = OmogMetaV1 {
        schema: "omog_meta_v1".into(),
        item_type: req.item_type.clone(),
        slug: req.slug.clone(),
        category: req.category.clone(),
        repo_id: req.repo_id.clone(),
        version: req.version.clone(),
        license: req.license.clone(),
        files: meta_files.clone(),
        verification: OmogMetaVerification {
            sha256_verified: cfg.vetting_enabled,
            vetting_status: vetting_status.clone(),
            quarantine_result,
            verified_at: now.clone(),
        },
        promoted_from: req.staging_path.to_string_lossy().to_string(),
        promoted_at: now,
    };

    // Fast path: single-drive / same-filesystem atomic rename
    let try_intra_fs = (cfg.storage_layout == "single_drive" || !cfg.archive_enabled)
        && req.staging_path.is_dir()
        && same_filesystem(&req.staging_path, &category_dir);

    if try_intra_fs && std::fs::rename(&req.staging_path, &final_dest).is_ok() {
        let meta_path = final_dest.join(SIDECAR_FILENAME);
        let mut mf = File::create(&meta_path)?;
        mf.write_all(serde_json::to_string_pretty(&meta)?.as_bytes())?;
        mf.sync_all()?;
        return Ok(PromotionOutcome::Promoted {
            dest_dir: final_dest,
            vetting_status,
            meta_path,
            file_count: meta_files.len(),
        });
    }

    // Cross-FS NTFS-safe path: copy into hidden .promoting-<id> on destination FS, fsync + re-hash, then atomic rename
    let promo_tmp = dest_root.join(format!(".promoting-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&promo_tmp)?;

    let mut pairs = Vec::new();
    collect_relative_files(&req.staging_path, &req.staging_path, &mut pairs)?;
    let sha_map: HashMap<String, String> = meta_files
        .iter()
        .map(|f| (f.path.clone(), f.sha256.clone()))
        .collect();

    for (src_abs, rel) in &pairs {
        let dst_abs = promo_tmp.join(rel);
        if let Some(parent) = dst_abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut reader = open_nofollow(src_abs)?;
        let mut writer = File::create(&dst_abs)?;
        std::io::copy(&mut reader, &mut writer)?;
        writer.sync_all()?;

        let (rehash, _) = sha256_file(&dst_abs)?;
        let rel_str = rel.to_string_lossy().to_string();
        if let Some(orig) = sha_map.get(&rel_str)
            && !orig.eq_ignore_ascii_case(&rehash)
        {
            let _ = std::fs::remove_dir_all(&promo_tmp);
            return Err(OmogError::VerifyFailed(format!(
                "post-copy re-hash mismatch on '{rel_str}'"
            )));
        }
    }

    let tmp_meta_path = promo_tmp.join(SIDECAR_FILENAME);
    let mut mf = File::create(&tmp_meta_path)?;
    mf.write_all(serde_json::to_string_pretty(&meta)?.as_bytes())?;
    mf.sync_all()?;

    std::fs::rename(&promo_tmp, &final_dest)?;

    // Cross-device copy + re-hash + atomic rename succeeded; clean up the staged copy
    // so NVMe staging does not leak disk space.
    if req.staging_path.is_dir() {
        let _ = std::fs::remove_dir_all(&req.staging_path);
    } else if req.staging_path.is_file() {
        let _ = std::fs::remove_file(&req.staging_path);
    }

    Ok(PromotionOutcome::Promoted {
        dest_dir: final_dest.clone(),
        vetting_status,
        meta_path: final_dest.join(SIDECAR_FILENAME),
        file_count: meta_files.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_gguf_bytes() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf
    }

    #[test]
    fn promotes_vetted_and_writes_omog_meta_v1() {
        let tmp = tempdir().unwrap();
        let staging = tmp.path().join("staging/demo");
        let archive = tmp.path().join("archive");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(staging.join("model.gguf"), sample_gguf_bytes()).unwrap();

        let cfg = OmogConfig {
            storage_layout: "two_tier".into(),
            staging_dir: tmp.path().join("staging"),
            weights_library_dir: archive.clone(),
            vetting_enabled: true,
            ..Default::default()
        };

        let out = promote_staged_item(
            &cfg,
            &PromoteRequest {
                transfer_id: "tx-1".into(),
                staging_path: staging.clone(),
                item_type: "model".into(),
                slug: "demo-model".into(),
                category: "llm".into(),
                repo_id: "org/demo".into(),
                version: "v1".into(),
                license: "MIT".into(),
                folder_name: "org__demo".into(),
                expected_sha256: None,
            },
        )
        .unwrap();

        match out {
            PromotionOutcome::Promoted {
                dest_dir,
                vetting_status,
                ..
            } => {
                assert_eq!(vetting_status, "vetted");
                let meta = read_sidecar_meta(&dest_dir).unwrap().unwrap();
                assert_eq!(meta.schema, "omog_meta_v1");
                assert_eq!(meta.verification.vetting_status, "vetted");
                assert!(
                    !staging.exists(),
                    "cross-device promotion must remove staged source dir after verified rename"
                );
            }
            other => panic!("expected Promoted, got {other:?}"),
        }
    }

    #[test]
    fn promotes_unvetted_flag_when_vetting_disabled() {
        let tmp = tempdir().unwrap();
        let staging = tmp.path().join("staging/unvetted-demo");
        let archive = tmp.path().join("archive");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(staging.join("raw.bin"), b"arbitrary weights").unwrap();

        let cfg = OmogConfig {
            storage_layout: "single_drive".into(),
            staging_dir: tmp.path().join("staging"),
            weights_library_dir: archive,
            vetting_enabled: false,
            ..Default::default()
        };

        let out = promote_staged_item(
            &cfg,
            &PromoteRequest {
                transfer_id: "tx-unvetted".into(),
                staging_path: staging,
                item_type: "model".into(),
                slug: "raw-demo".into(),
                category: "llm".into(),
                repo_id: "org/raw".into(),
                version: "v1".into(),
                license: "Apache-2.0".into(),
                folder_name: "org__raw".into(),
                expected_sha256: None,
            },
        )
        .unwrap();

        match out {
            PromotionOutcome::Promoted {
                dest_dir,
                vetting_status,
                ..
            } => {
                assert_eq!(vetting_status, "unvetted");
                let meta = read_sidecar_meta(&dest_dir).unwrap().unwrap();
                assert_eq!(meta.verification.vetting_status, "unvetted");
                assert_eq!(meta.verification.quarantine_result, "skipped_unvetted");
            }
            other => panic!("expected Promoted, got {other:?}"),
        }
    }

    #[test]
    fn blocks_malicious_payload_into_quarantine_when_vetting_enabled() {
        let tmp = tempdir().unwrap();
        let staging = tmp.path().join("staging/bad-demo");
        let archive = tmp.path().join("archive");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(
            staging.join("evil.pkl"),
            b"\x80\x04cposix\nsystem\n(X\x02\x00\x00\x00id\ntR.",
        )
        .unwrap();

        let cfg = OmogConfig {
            staging_dir: tmp.path().join("staging"),
            weights_library_dir: archive.clone(),
            vetting_enabled: true,
            ..Default::default()
        };

        let out = promote_staged_item(
            &cfg,
            &PromoteRequest {
                transfer_id: "tx-bad".into(),
                staging_path: staging,
                item_type: "model".into(),
                slug: "bad-demo".into(),
                category: "llm".into(),
                repo_id: "evil/bad".into(),
                version: "v1".into(),
                license: "MIT".into(),
                folder_name: "evil__bad".into(),
                expected_sha256: None,
            },
        )
        .unwrap();

        match out {
            PromotionOutcome::Quarantined { report } => {
                assert_eq!(report.check_name, "pickle_code_exec_scan");
                assert!(!archive.join("llm/evil__bad").exists());
            }
            other => panic!("expected Quarantined, got {other:?}"),
        }
    }

    #[test]
    fn datasets_promote_into_separate_datasets_dir_only_when_enabled() {
        for separate in [true, false] {
            let tmp = tempdir().unwrap();
            let staging = tmp.path().join("staging/ds");
            let models = tmp.path().join("Models");
            let datasets = tmp.path().join("Datasets");
            std::fs::create_dir_all(&staging).unwrap();
            std::fs::write(staging.join("train.jsonl"), b"{}\n").unwrap();
            let cfg = OmogConfig {
                staging_dir: tmp.path().join("staging"),
                weights_library_dir: models.clone(),
                separate_datasets_dir: separate,
                datasets_library_dir: datasets.clone(),
                ..Default::default()
            };
            let out = promote_staged_item(
                &cfg,
                &PromoteRequest {
                    transfer_id: "tx-ds".into(),
                    staging_path: staging,
                    item_type: "dataset".into(),
                    slug: "demo-ds".into(),
                    category: "text".into(),
                    repo_id: "org/demo-ds".into(),
                    version: "v1".into(),
                    license: "MIT".into(),
                    folder_name: "org__demo-ds".into(),
                    expected_sha256: None,
                },
            )
            .unwrap();
            match out {
                PromotionOutcome::Promoted { dest_dir, .. } => {
                    let root = if separate { &datasets } else { &models };
                    assert!(dest_dir.starts_with(root), "separate={separate}: {}", dest_dir.display());
                }
                other => panic!("expected Promoted, got {other:?}"),
            }
        }
    }
}
