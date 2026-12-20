use crate::error::{OmogError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileVerification {
    pub rel_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub expected_sha256: Option<String>,
    pub sha256_ok: bool,
    pub format_detected: String,
    pub header_ok: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationReport {
    pub root: PathBuf,
    pub asset_type: String,
    pub passed: bool,
    pub path_safety_ok: bool,
    pub signature_status: String,
    pub files: Vec<FileVerification>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolSignatureMeta {
    pub scheme: Option<String>,
    pub signer: Option<String>,
    pub signature_file: Option<String>,
    pub verified: bool,
}

const NTFS_FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '\\', '|', '?', '*'];
const NTFS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn validate_relative_path(rel: &Path) -> Result<()> {
    if rel.is_absolute() {
        return Err(OmogError::UnsafePath {
            path: rel.to_path_buf(),
            reason: "absolute path not allowed".into(),
        });
    }
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(OmogError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "path traversal component rejected".into(),
                });
            }
            Component::CurDir => continue,
            Component::Normal(os) => {
                has_normal = true;
                let seg = os.to_str().ok_or_else(|| OmogError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "non-UTF-8 path segment".into(),
                })?;
                if seg.is_empty() {
                    return Err(OmogError::UnsafePath {
                        path: rel.to_path_buf(),
                        reason: "empty path segment".into(),
                    });
                }
                if seg.ends_with('.') || seg.ends_with(' ') {
                    return Err(OmogError::UnsafePath {
                        path: rel.to_path_buf(),
                        reason: format!("NTFS trailing dot or space in '{seg}'"),
                    });
                }
                if seg.chars().any(|c| c.is_control() || NTFS_FORBIDDEN_CHARS.contains(&c)) {
                    return Err(OmogError::UnsafePath {
                        path: rel.to_path_buf(),
                        reason: format!("NTFS forbidden character in '{seg}'"),
                    });
                }
                let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
                if NTFS_RESERVED_NAMES.contains(&stem.as_str()) {
                    return Err(OmogError::UnsafePath {
                        path: rel.to_path_buf(),
                        reason: format!("NTFS reserved device name '{seg}'"),
                    });
                }
            }
        }
    }
    if !has_normal {
        return Err(OmogError::UnsafePath {
            path: rel.to_path_buf(),
            reason: "empty relative path".into(),
        });
    }
    Ok(())
}

pub fn check_case_collisions(paths: &[PathBuf]) -> Result<()> {
    let mut seen: HashSet<String> = HashSet::new();
    for p in paths {
        validate_relative_path(p)?;
        let key = p.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(OmogError::UnsafePath {
                path: p.clone(),
                reason: "case-insensitive filename collision for NTFS target".into(),
            });
        }
    }
    Ok(())
}

pub fn open_nofollow(path: &Path) -> Result<File> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(OmogError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symlinks are forbidden".into(),
        });
    }
    if !meta.file_type().is_file() {
        return Err(OmogError::UnsafePath {
            path: path.to_path_buf(),
            reason: "expected a regular file".into(),
        });
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(libc_o_nofollow());
    }
    Ok(opts.open(path)?)
}

#[cfg(unix)]
fn libc_o_nofollow() -> i32 {
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    {
        0o100000
    }
    #[cfg(all(target_os = "linux", not(any(target_arch = "aarch64", target_arch = "arm"))))]
    {
        0o400000
    }
    #[cfg(not(target_os = "linux"))]
    {
        0x0100
    }
}

pub fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut f = open_nofollow(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

pub fn inspect_header(path: &Path) -> Result<(String, bool, Vec<String>)> {
    let mut f = open_nofollow(path)?;
    let file_len = f.metadata()?.len();
    let mut head = [0u8; 64];
    let n = f.read(&mut head)?;
    let slice = &head[..n];
    let name_lower = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if name_lower.ends_with(".gguf") {
        if n >= 4 && &slice[0..4] == b"GGUF" {
            let version = if n >= 8 {
                u32::from_le_bytes([slice[4], slice[5], slice[6], slice[7]])
            } else {
                0
            };
            return Ok(("gguf".into(), true, vec![format!("GGUF v{version}")]));
        }
        return Ok(("gguf".into(), false, vec!["missing GGUF magic bytes".into()]));
    }

    if name_lower.ends_with(".safetensors") {
        if n < 8 {
            return Ok(("safetensors".into(), false, vec!["file too small for safetensors header".into()]));
        }
        let header_len = u64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]);
        if header_len == 0 || header_len > 100 * 1024 * 1024 || header_len + 8 > file_len {
            return Ok(("safetensors".into(), false, vec![format!("invalid safetensors header length {header_len}")]));
        }
        f.seek(SeekFrom::Start(8))?;
        let mut hdr = vec![0u8; header_len as usize];
        f.read_exact(&mut hdr)?;
        let parsed: std::result::Result<serde_json::Value, _> = serde_json::from_slice(&hdr);
        return match parsed {
            Ok(v) if v.is_object() => Ok(("safetensors".into(), true, vec![format!("valid JSON header ({header_len} bytes)")])),
            _ => Ok(("safetensors".into(), false, vec!["corrupt safetensors JSON header".into()])),
        };
    }

    if name_lower.ends_with(".pkl") || name_lower.ends_with(".pt") || name_lower.ends_with(".bin") {
        return Ok(("pickle-risk".into(), true, vec!["legacy pickle/bin format detected; review before loading".into()]));
    }

    if n >= 2 && slice[0] == 0x1f && slice[1] == 0x8b {
        return Ok(("gzip".into(), true, vec!["gzip/tar.gz header valid".into()]));
    }
    if n >= 4 && &slice[0..4] == b"PK\x03\x04" {
        return Ok(("zip".into(), true, vec!["zip header valid".into()]));
    }
    if (n >= 15 && slice.starts_with(b"# v2 git bundle")) || (n >= 15 && slice.starts_with(b"# v3 git bundle")) {
        return Ok(("git-bundle".into(), true, vec!["git bundle header valid".into()]));
    }
    if n >= 4 && &slice[0..4] == b"\x7fELF" {
        return Ok(("elf".into(), true, vec!["ELF binary header valid".into()]));
    }
    if file_len >= 265 {
        f.seek(SeekFrom::Start(257))?;
        let mut magic = [0u8; 5];
        if f.read_exact(&mut magic).is_ok() && &magic == b"ustar" {
            return Ok(("tar".into(), true, vec!["POSIX ustar archive valid".into()]));
        }
    }

    Ok(("generic".into(), true, vec![]))
}

pub fn collect_safe_files(root: &Path) -> Result<Vec<PathBuf>> {
    let meta = std::fs::symlink_metadata(root)?;
    if meta.file_type().is_symlink() {
        return Err(OmogError::UnsafePath {
            path: root.to_path_buf(),
            reason: "root path is a symlink".into(),
        });
    }
    if meta.is_file() {
        let name = root
            .file_name()
            .ok_or_else(|| OmogError::InvalidArg("file path has no filename".into()))?;
        let rel = PathBuf::from(name);
        validate_relative_path(&rel)?;
        return Ok(vec![rel]);
    }
    let mut out = Vec::new();
    walk_dir_safe(root, root, &mut out)?;
    check_case_collisions(&out)?;
    out.sort();
    Ok(out)
}

fn walk_dir_safe(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(OmogError::UnsafePath {
                path,
                reason: "symlink inside archive rejected".into(),
            });
        }
        let rel = path
            .strip_prefix(base)
            .map_err(|e| OmogError::VerifyFailed(e.to_string()))?
            .to_path_buf();
        validate_relative_path(&rel)?;
        if meta.is_dir() {
            walk_dir_safe(base, &path, out)?;
        } else if meta.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

pub fn verify_path(
    root: &Path,
    asset_type: &str,
    expected_hashes: Option<&BTreeMap<String, String>>,
    sig_meta: Option<&ToolSignatureMeta>,
) -> Result<VerificationReport> {
    let mut errors = Vec::new();
    let is_single_file = std::fs::symlink_metadata(root)
        .map(|m| m.is_file())
        .unwrap_or(false);

    let rel_files = match collect_safe_files(root) {
        Ok(f) => f,
        Err(e) => {
            return Ok(VerificationReport {
                root: root.to_path_buf(),
                asset_type: asset_type.to_string(),
                passed: false,
                path_safety_ok: false,
                signature_status: "not_checked".into(),
                files: vec![],
                errors: vec![e.to_string()],
            });
        }
    };

    let mut files = Vec::new();
    for rel in &rel_files {
        let full = if is_single_file {
            root.to_path_buf()
        } else {
            root.join(rel)
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let (sha256, size_bytes) = sha256_file(&full)?;
        let (format_detected, header_ok, notes) = inspect_header(&full)?;
        let expected_sha256 = expected_hashes.and_then(|m| m.get(&rel_str).cloned());
        let sha256_ok = match &expected_sha256 {
            Some(exp) => exp.eq_ignore_ascii_case(&sha256),
            None => true,
        };
        if !sha256_ok {
            errors.push(format!("SHA-256 mismatch for {rel_str}"));
        }
        if !header_ok {
            errors.push(format!("header check failed for {rel_str} ({format_detected})"));
        }
        files.push(FileVerification {
            rel_path: rel_str,
            size_bytes,
            sha256,
            expected_sha256,
            sha256_ok,
            format_detected,
            header_ok,
            notes,
        });
    }

    if let Some(expected) = expected_hashes {
        let present: HashSet<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        for key in expected.keys() {
            if !present.contains(key.as_str()) {
                errors.push(format!("missing expected file: {key}"));
            }
        }
    }

    let signature_status = match sig_meta {
        Some(s) if s.verified => format!("verified ({})", s.scheme.as_deref().unwrap_or("unknown")),
        Some(s) if s.scheme.is_some() => format!("unverified ({})", s.scheme.as_deref().unwrap_or("unknown")),
        _ => "none".to_string(),
    };

    let passed = errors.is_empty() && !files.is_empty();
    Ok(VerificationReport {
        root: root.to_path_buf(),
        asset_type: asset_type.to_string(),
        passed,
        path_safety_ok: true,
        signature_status,
        files,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rejects_ntfs_hazards_and_traversal() {
        assert!(validate_relative_path(Path::new("../escape.gguf")).is_err());
        assert!(validate_relative_path(Path::new("bad:name.gguf")).is_err());
        assert!(validate_relative_path(Path::new("trailing.")).is_err());
        assert!(validate_relative_path(Path::new("CON.gguf")).is_err());
        assert!(validate_relative_path(Path::new("dir/good-model_Q4_K_M.gguf")).is_ok());
    }

    #[test]
    fn detects_case_collisions() {
        let paths = vec![PathBuf::from("Model.gguf"), PathBuf::from("model.gguf")];
        assert!(check_case_collisions(&paths).is_err());
    }

    #[test]
    fn verifies_gguf_and_safetensors_headers() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("demo.gguf"), b"GGUF\x03\x00\x00\x00extra-bytes").unwrap();
        let hdr = br#"{"__metadata__":{"format":"pt"}}"#;
        let mut st_bytes = (hdr.len() as u64).to_le_bytes().to_vec();
        st_bytes.extend_from_slice(hdr);
        std::fs::write(dir.path().join("weights.safetensors"), &st_bytes).unwrap();
        let rep = verify_path(dir.path(), "weight", None, None).unwrap();
        assert!(rep.passed);
        assert_eq!(rep.files.len(), 2);
        std::fs::write(dir.path().join("corrupt.gguf"), b"NOT_GGUF").unwrap();
        let rep2 = verify_path(dir.path(), "weight", None, None).unwrap();
        assert!(!rep2.passed);
    }

    #[test]
    fn verifies_tool_headers() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("tool.tar.gz"), b"\x1f\x8b\x08\x00payload").unwrap();
        std::fs::write(dir.path().join("bin"), b"\x7fELF\x02\x01\x01\x00").unwrap();
        let rep = verify_path(dir.path(), "tool", None, None).unwrap();
        assert!(rep.passed);
        assert!(rep.files.iter().any(|f| f.format_detected == "gzip"));
        assert!(rep.files.iter().any(|f| f.format_detected == "elf"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("real.gguf");
        std::fs::write(&target, b"GGUF\x03\x00\x00\x00").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("link.gguf")).unwrap();
        let rep = verify_path(dir.path(), "weight", None, None).unwrap();
        assert!(!rep.passed);
        assert!(!rep.path_safety_ok);
    }
}
