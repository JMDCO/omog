use crate::error::{OmogError, Result};
use crate::verify::{collect_safe_files, open_nofollow, sha256_file};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromotionResult {
    pub source_dir: PathBuf,
    pub dest_dir: PathBuf,
    pub files_promoted: usize,
    pub total_bytes: u64,
    pub verified_hashes: BTreeMap<String, String>,
}

pub fn promote_atomic(
    quarantine_src: &Path,
    dest_root: &Path,
    category: &str,
    org_model_folder: &str,
) -> Result<PromotionResult> {
    if !quarantine_src.exists() {
        return Err(OmogError::NotFound(format!(
            "quarantine source does not exist: {}",
            quarantine_src.display()
        )));
    }
    crate::verify::validate_relative_path(Path::new(category))?;
    crate::verify::validate_relative_path(Path::new(org_model_folder))?;

    let rel_files = collect_safe_files(quarantine_src)?;
    if rel_files.is_empty() {
        return Err(OmogError::VerifyFailed("no files found in quarantine source".into()));
    }

    let is_single_file = fs::symlink_metadata(quarantine_src)?.is_file();
    let category_dir = dest_root.join(category);
    fs::create_dir_all(&category_dir)?;

    let final_dest = category_dir.join(org_model_folder);
    if final_dest.exists() {
        return Err(OmogError::VerifyFailed(format!(
            "destination already exists: {}",
            final_dest.display()
        )));
    }

    let temp_name = format!(".promoting-{}", Uuid::new_v4().simple());
    let temp_dir = dest_root.join(&temp_name);
    fs::create_dir_all(&temp_dir)?;

    let outcome: Result<(BTreeMap<String, String>, u64)> = (|| {
        let mut hashes = BTreeMap::new();
        let mut total_bytes = 0u64;

        for rel in &rel_files {
            let src_file = if is_single_file {
                quarantine_src.to_path_buf()
            } else {
                quarantine_src.join(rel)
            };
            let (src_hash, src_size) = sha256_file(&src_file)?;

            let dst_file = temp_dir.join(rel);
            if let Some(parent) = dst_file.parent() {
                fs::create_dir_all(parent)?;
            }

            let mut reader = open_nofollow(&src_file)?;
            let mut writer = File::create(&dst_file)?;
            io::copy(&mut reader, &mut writer)?;
            writer.flush()?;
            writer.sync_all()?;
            drop(writer);

            try_set_permissions_ntfs_safe(&dst_file);

            let (dst_hash, dst_size) = sha256_file(&dst_file)?;
            if src_hash != dst_hash || src_size != dst_size {
                return Err(OmogError::VerifyFailed(format!(
                    "post-copy verification mismatch for {}",
                    rel.display()
                )));
            }
            hashes.insert(rel.to_string_lossy().replace('\\', "/"), dst_hash);
            total_bytes += dst_size;
        }

        fs::rename(&temp_dir, &final_dest)?;
        Ok((hashes, total_bytes))
    })();

    match outcome {
        Ok((verified_hashes, total_bytes)) => Ok(PromotionResult {
            source_dir: quarantine_src.to_path_buf(),
            dest_dir: final_dest,
            files_promoted: verified_hashes.len(),
            total_bytes,
            verified_hashes,
        }),
        Err(e) => {
            let _ = fs::remove_dir_all(&temp_dir);
            Err(e)
        }
    }
}

fn try_set_permissions_ntfs_safe(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o644);
            if let Err(err) = fs::set_permissions(path, perms) {
                let raw = err.raw_os_error();
                if raw != Some(1) && raw != Some(95) {
                    tracing::debug!("non-fatal chmod error on {}: {}", path.display(), err);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn promotes_atomically_and_verifies_hashes() {
        let q = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let model_dir = q.path().join("model");
        fs::create_dir_all(&model_dir).unwrap();
        fs::write(model_dir.join("demo-Q4_K_M.gguf"), b"GGUF\x03\x00\x00\x00hello").unwrap();
        let res = promote_atomic(&model_dir, dst.path(), "LLM", "Unsloth__Demo").unwrap();
        assert_eq!(res.files_promoted, 1);
        assert!(res.dest_dir.join("demo-Q4_K_M.gguf").exists());
        let leftovers: Vec<_> = fs::read_dir(dst.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".promoting-"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
