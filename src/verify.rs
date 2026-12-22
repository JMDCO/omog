use crate::error::{OmogError, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

const NTFS_FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '\\', '|', '?', '*'];
const NTFS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

const PICKLE_EXTENSIONS: &[&str] = &["pkl", "pickle", "bin", "pt", "pth", "ckpt"];
const SUSPICIOUS_SCRIPT_EXTS: &[&str] = &[
    "sh", "bash", "zsh", "py", "pyw", "bat", "cmd", "ps1", "exe", "dll", "so", "dylib", "vbs",
    "js", "mjs", "com", "scr",
];
const DANGEROUS_PICKLE_TOKENS: &[&str] = &[
    "posix",
    "nt",
    "os",
    "subprocess",
    "builtins",
    "__builtin__",
    "eval",
    "exec",
    "importlib",
    "sys",
    "socket",
    "shutil",
    "urllib",
    "requests",
    "__reduce__",
    "__reduce_ex__",
    "system",
    "popen",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VettingCheckResult {
    pub check_name: String,
    pub passed: bool,
    pub severity: String, // "info" | "warning" | "critical"
    pub failing_file: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuarantineReport {
    pub transfer_id: String,
    pub failing_file: String,
    pub check_name: String,
    pub severity: String,
    pub reason: String,
    pub remediation_steps: Vec<String>,
    pub quarantined_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileVerifyResult {
    pub relative_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub format: String,
    pub header_ok: bool,
    pub has_pickle: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyReport {
    pub passed: bool,
    /// "vetted" | "unvetted" | "quarantined"
    pub vetting_status: String,
    pub checks: Vec<VettingCheckResult>,
    pub quarantine_report: Option<QuarantineReport>,
    pub files: Vec<FileVerifyResult>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn validate_relative_path(rel: &Path) -> Result<()> {
    if rel.is_absolute() {
        return Err(OmogError::UnsafePath {
            path: rel.to_path_buf(),
            reason: "absolute paths are forbidden in torrent/package metadata".into(),
        });
    }
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            Component::ParentDir => {
                return Err(OmogError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "parent directory traversal ('..') is forbidden".into(),
                });
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(OmogError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "rooted path component is forbidden".into(),
                });
            }
            Component::CurDir => {}
            Component::Normal(os_seg) => {
                has_normal = true;
                let seg = os_seg.to_str().ok_or_else(|| OmogError::UnsafePath {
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
                if seg
                    .chars()
                    .any(|c| c.is_control() || NTFS_FORBIDDEN_CHARS.contains(&c))
                {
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

/// Scans a byte slice for Python pickle protocol headers and dangerous code-execution opcodes/imports.
pub fn scan_pickle_bytes(data: &[u8]) -> (bool, Option<String>) {
    if data.is_empty() {
        return (false, None);
    }
    let is_proto_header = data.len() >= 2 && data[0] == 0x80 && (2..=5).contains(&data[1]);
    let has_reduce_opcode = data.contains(&b'R') || data.contains(&0x93) || data.contains(&0x81);

    let mut found_tokens: Vec<&str> = Vec::new();
    for tok in DANGEROUS_PICKLE_TOKENS {
        let tb = tok.as_bytes();
        if tb.len() > data.len() {
            continue;
        }
        for pos in 0..=(data.len() - tb.len()) {
            if &data[pos..pos + tb.len()] == tb {
                let before = if pos > 0 { data[pos - 1] } else { 0 };
                let after = data.get(pos + tb.len()).copied().unwrap_or(0);
                let boundary_before = pos == 0
                    || before == b'c'
                    || before == b'\n'
                    || before < 0x20
                    || before == b'.';
                let boundary_after =
                    after == 0 || after == b'\n' || after < 0x20 || after == b'.';
                if boundary_before && boundary_after {
                    found_tokens.push(tok);
                    break;
                }
            }
        }
    }

    let is_pickle = is_proto_header || (!found_tokens.is_empty() && has_reduce_opcode);
    if is_pickle && !found_tokens.is_empty() && has_reduce_opcode {
        let joined = found_tokens.join(", ");
        return (
            true,
            Some(format!(
                "malicious pickle code-execution payload detected (dangerous symbols: {joined})"
            )),
        );
    }
    (is_pickle, None)
}

/// Inspects a file for raw pickle or zip-wrapped PyTorch checkpoint (`PK\x03\x04` containing `*.pkl`).
pub fn scan_file_for_pickle(path: &Path) -> Result<(bool, Option<String>)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut f = open_nofollow(path)?;
    let mut prefix = [0u8; 4];
    let n = f.read(&mut prefix)?;
    let slice = &prefix[..n];

    // Check zip-wrapped PyTorch checkpoint (PK\x03\x04)
    if slice.len() >= 4 && slice == b"PK\x03\x04" {
        let file = open_nofollow(path)?;
        if let Ok(mut archive) = zip::ZipArchive::new(file) {
            for i in 0..archive.len() {
                if let Ok(entry) = archive.by_index(i) {
                    let orig_name = entry.name().to_string();
                    let ename = orig_name.to_ascii_lowercase();
                    if ename.ends_with(".pkl") || ename.ends_with(".pickle") || ename.ends_with("/data.pkl") {
                        let mut buf = Vec::new();
                        let cap = entry.size().min(4 * 1024 * 1024) as usize;
                        buf.reserve(cap);
                        let _ = entry.take(4 * 1024 * 1024).read_to_end(&mut buf);
                        let (_, danger) = scan_pickle_bytes(&buf);
                        if let Some(reason) = danger {
                            return Ok((
                                true,
                                Some(format!(
                                    "PyTorch zip checkpoint entry '{}' failed pickle scan: {reason}",
                                    orig_name
                                )),
                            ));
                        }
                        return Ok((true, None));
                    }
                }
            }
        }
    }

    // Raw pickle scan for pickle extensions or pickle magic header (0x80 0x02..=0x05)
    let is_pickle_magic = slice.len() >= 2 && slice[0] == 0x80 && (2..=5).contains(&slice[1]);
    if PICKLE_EXTENSIONS.contains(&ext.as_str()) || is_pickle_magic {
        let f2 = open_nofollow(path)?;
        let mut buf = Vec::new();
        let _ = f2.take(4 * 1024 * 1024).read_to_end(&mut buf);
        let (is_pkl, danger) = scan_pickle_bytes(&buf);
        if let Some(reason) = danger {
            return Ok((true, Some(reason)));
        }
        if is_pkl || matches!(ext.as_str(), "pkl" | "pickle") {
            return Ok((true, None));
        }
    }

    Ok((false, None))
}

/// Validates GGUF and SafeTensors headers AND payload bounds.
pub fn inspect_header_and_bounds(path: &Path) -> Result<(String, bool, Option<String>, Vec<String>)> {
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

    // 1. GGUF validation
    if name_lower.ends_with(".gguf") || (slice.len() >= 4 && &slice[0..4] == b"GGUF") {
        if slice.len() < 24 || &slice[0..4] != b"GGUF" {
            return Ok((
                "gguf".into(),
                false,
                Some("GGUF file has invalid magic or truncated 24-byte header".into()),
                vec![],
            ));
        }
        let version = u32::from_le_bytes([slice[4], slice[5], slice[6], slice[7]]);
        let tensor_count = u64::from_le_bytes([
            slice[8], slice[9], slice[10], slice[11], slice[12], slice[13], slice[14], slice[15],
        ]);
        let kv_count = u64::from_le_bytes([
            slice[16], slice[17], slice[18], slice[19], slice[20], slice[21], slice[22], slice[23],
        ]);
        if !(2..=3).contains(&version) {
            return Ok((
                "gguf".into(),
                false,
                Some(format!("unsupported GGUF version {version} (expected 2 or 3)")),
                vec![],
            ));
        }
        if tensor_count > 1_000_000 || kv_count > 1_000_000 {
            return Ok((
                "gguf".into(),
                false,
                Some(format!(
                    "GGUF header bounds exceeded (tensor_count={tensor_count}, kv_count={kv_count})"
                )),
                vec![],
            ));
        }
        return Ok(("gguf".into(), true, None, vec![]));
    }

    // 2. SafeTensors validation (header JSON + tensor byte offset bounds)
    if name_lower.ends_with(".safetensors") {
        if slice.len() < 8 {
            return Ok((
                "safetensors".into(),
                false,
                Some("SafeTensors file shorter than 8-byte header length".into()),
                vec![],
            ));
        }
        let header_len = u64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]);
        if header_len == 0 || header_len > 100 * 1024 * 1024 || 8 + header_len > file_len {
            return Ok((
                "safetensors".into(),
                false,
                Some(format!(
                    "SafeTensors header length {header_len} out of bounds for file size {file_len}"
                )),
                vec![],
            ));
        }
        let mut f2 = open_nofollow(path)?;
        let mut prefix = [0u8; 8];
        f2.read_exact(&mut prefix)?;
        let mut hdr_buf = vec![0u8; header_len as usize];
        f2.read_exact(&mut hdr_buf)?;
        let parsed: serde_json::Value = match serde_json::from_slice(&hdr_buf) {
            Ok(v) => v,
            Err(e) => {
                return Ok((
                    "safetensors".into(),
                    false,
                    Some(format!("SafeTensors header is invalid JSON: {e}")),
                    vec![],
                ));
            }
        };
        let Some(map) = parsed.as_object() else {
            return Ok((
                "safetensors".into(),
                false,
                Some("SafeTensors header must be a JSON object".into()),
                vec![],
            ));
        };
        let payload_len = file_len - (8 + header_len);
        for (tensor_name, val) in map {
            if tensor_name == "__metadata__" {
                continue;
            }
            if let Some(offsets) = val.get("data_offsets").and_then(|o| o.as_array()) {
                if offsets.len() != 2 {
                    return Ok((
                        "safetensors".into(),
                        false,
                        Some(format!(
                            "SafeTensors tensor '{tensor_name}' has invalid data_offsets length"
                        )),
                        vec![],
                    ));
                }
                let start = offsets[0].as_u64();
                let end = offsets[1].as_u64();
                match (start, end) {
                    (Some(s), Some(e)) if s <= e && e <= payload_len => {}
                    (Some(s), Some(e)) => {
                        return Ok((
                            "safetensors".into(),
                            false,
                            Some(format!(
                                "SafeTensors tensor '{tensor_name}' byte range [{s}, {e}] exceeds payload size {payload_len}"
                            )),
                            vec![],
                        ));
                    }
                    _ => {
                        return Ok((
                            "safetensors".into(),
                            false,
                            Some(format!(
                                "SafeTensors tensor '{tensor_name}' has non-integer data_offsets"
                            )),
                            vec![],
                        ));
                    }
                }
            }
        }
        return Ok(("safetensors".into(), true, None, vec![]));
    }

    // 3. Archives & executables
    if slice.len() >= 4 && &slice[0..4] == b"\x7fELF" {
        return Ok(("elf".into(), true, None, vec![]));
    }
    if slice.len() >= 2 && &slice[0..2] == b"#!" {
        return Ok(("script".into(), true, None, vec![]));
    }
    if slice.len() >= 2 && slice[0] == 0x1f && slice[1] == 0x8b {
        return Ok(("gzip".into(), true, None, vec![]));
    }
    if slice.len() >= 4 && &slice[0..4] == b"PK\x03\x04" {
        return Ok(("zip".into(), true, None, vec![]));
    }

    Ok(("binary".into(), true, None, vec![]))
}

fn check_suspicious_file(rel: &Path, format: &str, asset_type: &str) -> Option<String> {
    // Tools legitimately contain executables, scripts, and archives.
    if asset_type.eq_ignore_ascii_case("tool") {
        return None;
    }
    let ext = rel
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if SUSPICIOUS_SCRIPT_EXTS.contains(&ext.as_str()) {
        return Some(format!(
            "unexpected executable or script file '.{ext}' inside {asset_type} weight pack"
        ));
    }
    if format == "elf" {
        return Some(format!(
            "unexpected ELF executable binary inside {asset_type} weight pack"
        ));
    }
    if format == "script" {
        return Some(format!(
            "unexpected shebang (#!) script inside {asset_type} weight pack"
        ));
    }
    None
}


/// Windows / native executable extensions (LeaderboardCoup hardening).
const NATIVE_BINARY_EXTS: &[&str] = &[
    "exe", "dll", "bat", "cmd", "ps1", "scr", "msi", "vbs", "com", "pif", "sys", "cpl", "hta",
];
const JS_PAYLOAD_EXTS: &[&str] = &["js", "mjs", "cjs"];
/// Extensions that are data, docs, or config and never executable source of a tool.
const DATA_OR_CONFIG_EXTS: &[&str] = &[
    "json", "jsonc", "json5", "jsonl", "md", "markdown", "txt", "rst", "yaml", "yml", "toml", "ini",
    "cfg", "csv", "tsv", "lock", "png", "jpg", "jpeg", "gif", "svg", "webp", "pdf",
];
const DATA_OR_CONFIG_NAMES: &[&str] = &["license", "licence", "notice", "readme", "changelog", ".gitignore", ".npmignore"];

fn ext_lower(rel: &Path) -> String {
    rel.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn file_name_lower(rel: &Path) -> String {
    rel.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Identifies a native executable by magic bytes, regardless of file extension:
/// ELF, PE (MZ + PE\0\0 signature), Mach-O (thin, 32/64, both endiannesses) and
/// Mach-O universal / Java class (0xCAFEBABE).
fn native_binary_magic(path: &Path) -> Result<Option<&'static str>> {
    use std::io::{Seek, SeekFrom};
    let mut f = open_nofollow(path)?;
    let mut head = [0u8; 64];
    let n = f.read(&mut head)?;
    let b = &head[..n];
    if b.len() >= 4 && &b[0..4] == b"\x7fELF" {
        return Ok(Some("ELF"));
    }
    const MACHO: &[[u8; 4]] = &[
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xca, 0xfe, 0xba, 0xbe],
        [0xbe, 0xba, 0xfe, 0xca],
    ];
    if b.len() >= 4 && MACHO.iter().any(|m| b[0..4] == m[..]) {
        return Ok(Some("Mach-O"));
    }
    if b.len() >= 2 && &b[0..2] == b"MZ" {
        let mut off = [0u8; 4];
        let mut sig_at: Option<u64> = None;
        if f.seek(SeekFrom::Start(0x3c)).is_ok() && f.read_exact(&mut off).is_ok() {
            sig_at = Some(u32::from_le_bytes(off) as u64);
        }
        if let Some(off) = sig_at
            && off >= 0x40
            && f.seek(SeekFrom::Start(off)).is_ok()
        {
            let mut sig = [0u8; 4];
            if f.read_exact(&mut sig).is_ok() && &sig == b"PE\0\0" {
                return Ok(Some("PE"));
            }
        }
    }
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageKind {
    /// Directory containing a SKILL.md skill definition.
    Skill,
    /// @tsconfig/* style or pure JSON/config package.
    ConfigOnly,
}

impl PackageKind {
    fn label(self) -> &'static str {
        match self {
            PackageKind::Skill => "skill package (SKILL.md)",
            PackageKind::ConfigOnly => "config-only package",
        }
    }
}

/// Detects config-only packages (e.g. @tsconfig/*) and SKILL.md skill packs,
/// which should never ship executable JavaScript payloads.
fn detect_config_or_skill_package(pairs: &[(PathBuf, PathBuf)]) -> Option<PackageKind> {
    if pairs.iter().any(|(_, rel)| file_name_lower(rel) == "skill.md") {
        return Some(PackageKind::Skill);
    }
    let mut saw_package_json = false;
    let mut tsconfig_named = false;
    let mut declares_code_entry = false;
    let mut other_config_json = false;
    let mut all_data_or_config = true;
    for (abs, rel) in pairs {
        let name = file_name_lower(rel);
        let ext = ext_lower(rel);
        if name == "package.json" {
            saw_package_json = true;
            if let Ok(mut f) = open_nofollow(abs) {
                let mut txt = String::new();
                let _ = f.by_ref().take(1024 * 1024).read_to_string(&mut txt);
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt)
                    && let Some(obj) = v.as_object()
                {
                    let pkg = obj.get("name").and_then(|n| n.as_str()).unwrap_or("").to_ascii_lowercase();
                    if pkg.starts_with("@tsconfig/") || pkg == "tsconfig" || pkg.starts_with("tsconfig-") {
                        tsconfig_named = true;
                    }
                    if ["bin", "main", "module", "exports", "browser", "scripts"]
                        .iter()
                        .any(|k| obj.get(*k).is_some_and(|v| !v.is_null()))
                    {
                        declares_code_entry = true;
                    }
                }
            }
        } else if ext == "json" || ext == "jsonc" {
            other_config_json = true;
        }
        let data_like = DATA_OR_CONFIG_EXTS.contains(&ext.as_str())
            || JS_PAYLOAD_EXTS.contains(&ext.as_str())
            || DATA_OR_CONFIG_NAMES.contains(&name.as_str());
        if !data_like {
            all_data_or_config = false;
        }
    }
    if tsconfig_named {
        return Some(PackageKind::ConfigOnly);
    }
    // Pure config JSON package: has package.json, declares no code entry point,
    // ships at least one other JSON config, and contains only data/config files.
    if saw_package_json && !declares_code_entry && other_config_json && all_data_or_config {
        return Some(PackageKind::ConfigOnly);
    }
    None
}

/// Check 4 payload hardening: unexpected JS in config-only / skill packages and
/// native binaries (by extension or by magic bytes) in non-binary packages.
fn check_payload_hardening(
    abs: &Path,
    rel: &Path,
    asset_type: &str,
    kind: Option<PackageKind>,
) -> Result<Option<String>> {
    let is_tool = asset_type.eq_ignore_ascii_case("tool");
    let ext = ext_lower(rel);

    if let Some(k) = kind
        && JS_PAYLOAD_EXTS.contains(&ext.as_str())
    {
        return Ok(Some(format!(
            "unexpected executable JavaScript '.{ext}' inside {}; config-only and skill packages must not ship JS payloads (LeaderboardCoup pattern)",
            k.label()
        )));
    }

    // Models/datasets are always non-binary packages; tools only when they are
    // config-only or skill packages (normal tool source repos may ship binaries).
    let non_binary_pkg = !is_tool || kind.is_some();
    if !non_binary_pkg {
        return Ok(None);
    }
    let pkg = kind.map(|k| k.label().to_string()).unwrap_or_else(|| format!("{asset_type} pack"));

    if NATIVE_BINARY_EXTS.contains(&ext.as_str()) {
        // Keep the pre-existing message for non-tool packs already covered by the script list.
        if !is_tool && SUSPICIOUS_SCRIPT_EXTS.contains(&ext.as_str()) {
            return Ok(None);
        }
        return Ok(Some(format!("suspicious Windows/native binary '.{ext}' inside {pkg}")));
    }
    if let Some(magic) = native_binary_magic(abs)? {
        if magic == "ELF" && !is_tool {
            // Already reported by check_suspicious_file for non-tool packs.
            return Ok(None);
        }
        return Ok(Some(format!(
            "disguised {magic} native executable (magic bytes{}) inside {pkg}",
            if ext.is_empty() { String::new() } else { format!(", named '.{ext}'") }
        )));
    }
    Ok(None)
}

fn collect_files(root: &Path, base: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let meta = std::fs::symlink_metadata(root)?;
    if meta.file_type().is_symlink() {
        return Err(OmogError::UnsafePath {
            path: root.to_path_buf(),
            reason: "symlinks are forbidden".into(),
        });
    }
    if meta.is_file() {
        let rel = if root == base {
            PathBuf::from(
                root.file_name()
                    .ok_or_else(|| OmogError::UnsafePath {
                        path: root.to_path_buf(),
                        reason: "file has no filename".into(),
                    })?,
            )
        } else {
            root.strip_prefix(base)
                .map_err(|_| OmogError::UnsafePath {
                    path: root.to_path_buf(),
                    reason: "failed to compute relative path".into(),
                })?
                .to_path_buf()
        };
        out.push((root.to_path_buf(), rel));
        return Ok(());
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            collect_files(&entry.path(), base, out)?;
        }
    }
    Ok(())
}

pub fn build_quarantine_report(
    transfer_id: &str,
    failing_file: &str,
    check_name: &str,
    severity: &str,
    reason: &str,
) -> QuarantineReport {
    QuarantineReport {
        transfer_id: transfer_id.to_string(),
        failing_file: failing_file.to_string(),
        check_name: check_name.to_string(),
        severity: severity.to_string(),
        reason: reason.to_string(),
        remediation_steps: vec![
            "Inspect the full vetting report and failing file before taking action.".into(),
            "Keep quarantined if you do not recognize the upstream publisher or file format.".into(),
            "Delete from quarantine to reclaim NVMe staging space (item will never be promoted or seeded while quarantined).".into(),
        ],
        quarantined_at: Utc::now().to_rfc3339(),
    }
}

/// Full 5-check malicious-code and integrity vetting gate.
pub fn verify_path_for_transfer(
    path: &Path,
    asset_type: &str,
    expected_sha256: Option<&HashMap<String, String>>,
    transfer_id: &str,
) -> Result<VerifyReport> {
    let mut pairs = Vec::new();
    if let Err(e) = collect_files(path, path, &mut pairs) {
        let reason = e.to_string();
        let file_str = path.to_string_lossy().to_string();
        let qr = build_quarantine_report(
            transfer_id,
            &file_str,
            "suspicious_file_script_scan",
            "critical",
            &reason,
        );
        return Ok(VerifyReport {
            passed: false,
            vetting_status: "quarantined".into(),
            checks: vec![VettingCheckResult {
                check_name: "suspicious_file_script_scan".into(),
                passed: false,
                severity: "critical".into(),
                failing_file: Some(file_str),
                reason: reason.clone(),
            }],
            quarantine_report: Some(qr),
            files: vec![],
            errors: vec![reason],
            warnings: vec![],
        });
    }

    let rels: Vec<PathBuf> = pairs.iter().map(|(_, r)| r.clone()).collect();
    if let Err(e) = check_case_collisions(&rels) {
        let reason = e.to_string();
        let qr = build_quarantine_report(
            transfer_id,
            &path.to_string_lossy(),
            "suspicious_file_script_scan",
            "critical",
            &reason,
        );
        return Ok(VerifyReport {
            passed: false,
            vetting_status: "quarantined".into(),
            checks: vec![VettingCheckResult {
                check_name: "suspicious_file_script_scan".into(),
                passed: false,
                severity: "critical".into(),
                failing_file: Some(path.to_string_lossy().to_string()),
                reason: reason.clone(),
            }],
            quarantine_report: Some(qr),
            files: vec![],
            errors: vec![reason],
            warnings: vec![],
        });
    }

    let mut files = Vec::new();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut first_failure: Option<(String, String, String, String)> = None;

    let mut sha_ok = true;
    let mut pickle_ok = true;
    let mut header_ok_all = true;
    let mut script_ok = true;
    let pkg_kind = detect_config_or_skill_package(&pairs);

    for (abs, rel) in pairs {
        let rel_str = rel.to_string_lossy().to_string();
        let (sha256, size_bytes) = sha256_file(&abs)?;

        // Check 1: SHA-256 verification
        if let Some(map) = expected_sha256
            && let Some(expected) = map.get(&rel_str)
            && !expected.eq_ignore_ascii_case(&sha256)
        {
            sha_ok = false;
            let msg = format!(
                "SHA-256 mismatch for '{rel_str}': expected {expected}, got {sha256}"
            );
            errors.push(msg.clone());
            if first_failure.is_none() {
                first_failure = Some((
                    rel_str.clone(),
                    "sha256_integrity".into(),
                    "critical".into(),
                    msg,
                ));
            }
        }

        // Check 2: Pickle & code-execution scan (raw pickle + zip-wrapped PyTorch checkpoints)
        let (has_pickle, pickle_danger) = scan_file_for_pickle(&abs)?;
        let mut f_warnings = Vec::new();
        if let Some(danger_msg) = pickle_danger {
            pickle_ok = false;
            errors.push(format!("{rel_str}: {danger_msg}"));
            if first_failure.is_none() {
                first_failure = Some((
                    rel_str.clone(),
                    "pickle_code_exec_scan".into(),
                    "critical".into(),
                    danger_msg,
                ));
            }
        } else if has_pickle {
            f_warnings.push(
                "Pickle-serialized checkpoint present; prefer SafeTensors or GGUF when available"
                    .into(),
            );
        }

        // Check 3: GGUF / SafeTensors header + payload bounds
        let (format, header_ok, header_err, hdr_warns) = inspect_header_and_bounds(&abs)?;
        f_warnings.extend(hdr_warns);
        if let Some(herr) = header_err {
            header_ok_all = false;
            errors.push(format!("{rel_str}: {herr}"));
            if first_failure.is_none() {
                first_failure = Some((
                    rel_str.clone(),
                    "header_payload_integrity".into(),
                    "critical".into(),
                    herr,
                ));
            }
        }

        // Check 4: Suspicious executables/scripts in weight/dataset packs
        let suspicious = match check_suspicious_file(&rel, &format, asset_type) {
            Some(e) => Some(e),
            None => check_payload_hardening(&abs, &rel, asset_type, pkg_kind)?,
        };
        if let Some(script_err) = suspicious {
            script_ok = false;
            errors.push(format!("{rel_str}: {script_err}"));
            if first_failure.is_none() {
                first_failure = Some((
                    rel_str.clone(),
                    "suspicious_file_script_scan".into(),
                    "critical".into(),
                    script_err,
                ));
            }
        }

        warnings.extend(f_warnings.iter().cloned());
        files.push(FileVerifyResult {
            relative_path: rel_str,
            size_bytes,
            sha256,
            format,
            header_ok,
            has_pickle,
            warnings: f_warnings,
        });
    }

    let passed = errors.is_empty();
    let quarantine_report = first_failure.map(|(file, check, sev, reason)| {
        build_quarantine_report(transfer_id, &file, &check, &sev, &reason)
    });

    let checks = vec![
        VettingCheckResult {
            check_name: "sha256_integrity".into(),
            passed: sha_ok,
            severity: if sha_ok { "info" } else { "critical" }.into(),
            failing_file: None,
            reason: if sha_ok {
                "Per-file SHA-256 digests computed and verified".into()
            } else {
                "One or more files failed SHA-256 verification".into()
            },
        },
        VettingCheckResult {
            check_name: "pickle_code_exec_scan".into(),
            passed: pickle_ok,
            severity: if pickle_ok { "info" } else { "critical" }.into(),
            failing_file: None,
            reason: if pickle_ok {
                "No malicious pickle opcodes or code-execution payloads detected".into()
            } else {
                "Malicious pickle / code-execution payload detected".into()
            },
        },
        VettingCheckResult {
            check_name: "header_payload_integrity".into(),
            passed: header_ok_all,
            severity: if header_ok_all { "info" } else { "critical" }.into(),
            failing_file: None,
            reason: if header_ok_all {
                "GGUF/SafeTensors headers and tensor byte offsets verified".into()
            } else {
                "Malformed header or out-of-bounds tensor offsets detected".into()
            },
        },
        VettingCheckResult {
            check_name: "suspicious_file_script_scan".into(),
            passed: script_ok,
            severity: if script_ok { "info" } else { "critical" }.into(),
            failing_file: None,
            reason: if script_ok {
                "No symlinks, path traversal, NTFS hazards, or unexpected scripts detected".into()
            } else {
                "Unexpected executable/script or unsafe path detected".into()
            },
        },
        VettingCheckResult {
            check_name: "quarantine_gate".into(),
            passed,
            severity: if passed { "info" } else { "critical" }.into(),
            failing_file: quarantine_report.as_ref().map(|q| q.failing_file.clone()),
            reason: if passed {
                "All vetting checks passed — eligible for promotion".into()
            } else {
                "Quarantined automatically — promotion and seeding blocked".into()
            },
        },
    ];

    Ok(VerifyReport {
        passed,
        vetting_status: if passed { "vetted" } else { "quarantined" }.into(),
        checks,
        quarantine_report,
        files,
        errors,
        warnings,
    })
}

pub fn verify_path(
    path: &Path,
    asset_type: &str,
    expected_sha256: Option<&HashMap<String, String>>,
    _expected_size: Option<u64>,
) -> Result<VerifyReport> {
    verify_path_for_transfer(path, asset_type, expected_sha256, "cli-verify")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn detects_malicious_raw_pickle() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("evil.pkl");
        // Protocol 4 pickle header + posix.system + REDUCE opcode
        let payload = b"\x80\x04cposix\nsystem\n(X\x02\x00\x00\x00id\ntR.";
        std::fs::write(&p, payload).unwrap();

        let rep = verify_path_for_transfer(&p, "model", None, "tx-evil-1").unwrap();
        assert!(!rep.passed);
        assert_eq!(rep.vetting_status, "quarantined");
        let qr = rep.quarantine_report.expect("expected quarantine report");
        assert_eq!(qr.check_name, "pickle_code_exec_scan");
        assert_eq!(qr.failing_file, "evil.pkl");
    }

    #[test]
    fn detects_malicious_pytorch_zip_checkpoint() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("model.pt");
        let file = File::create(&p).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("archive/data.pkl", opts).unwrap();
        zip.write_all(b"\x80\x02csubprocess\nPopen\nR.").unwrap();
        zip.finish().unwrap();

        let rep = verify_path_for_transfer(&p, "model", None, "tx-evil-zip").unwrap();
        assert!(!rep.passed);
        assert_eq!(rep.vetting_status, "quarantined");
        let qr = rep.quarantine_report.expect("expected quarantine report");
        assert_eq!(qr.check_name, "pickle_code_exec_scan");
        assert!(qr.reason.contains("archive/data.pkl"));
    }

    #[test]
    fn validates_safetensors_payload_bounds() {
        let dir = tempdir().unwrap();
        // Valid safetensors
        let good = dir.path().join("good.safetensors");
        let hdr = br#"{"w":{"dtype":"F16","shape":[2],"data_offsets":[0,4]}}"#;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(hdr.len() as u64).to_le_bytes());
        bytes.extend_from_slice(hdr);
        bytes.extend_from_slice(&[0u8; 4]);
        std::fs::write(&good, &bytes).unwrap();
        let ok_rep = verify_path(&good, "model", None, None).unwrap();
        assert!(ok_rep.passed);
        assert_eq!(ok_rep.vetting_status, "vetted");

        // Out-of-bounds tensor offsets
        let bad = dir.path().join("bad.safetensors");
        let bad_hdr = br#"{"w":{"dtype":"F16","shape":[2],"data_offsets":[0,9999]}}"#;
        let mut bad_bytes = Vec::new();
        bad_bytes.extend_from_slice(&(bad_hdr.len() as u64).to_le_bytes());
        bad_bytes.extend_from_slice(bad_hdr);
        bad_bytes.extend_from_slice(&[0u8; 4]);
        std::fs::write(&bad, &bad_bytes).unwrap();
        let bad_rep = verify_path(&bad, "model", None, None).unwrap();
        assert!(!bad_rep.passed);
        assert_eq!(bad_rep.vetting_status, "quarantined");
        assert_eq!(
            bad_rep.quarantine_report.unwrap().check_name,
            "header_payload_integrity"
        );
    }

    #[test]
    fn validates_gguf_header_bounds() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("ok.gguf");
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&12u64.to_le_bytes());
        buf.extend_from_slice(&4u64.to_le_bytes());
        std::fs::write(&p, &buf).unwrap();
        let rep = verify_path(&p, "model", None, None).unwrap();
        assert!(rep.passed);
    }

    #[test]
    fn flags_unexpected_script_in_weight_pack() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("install.sh");
        std::fs::write(&p, b"#!/bin/sh\necho pwned\n").unwrap();
        let rep = verify_path(&p, "model", None, None).unwrap();
        assert!(!rep.passed);
        assert_eq!(
            rep.quarantine_report.unwrap().check_name,
            "suspicious_file_script_scan"
        );
    }

    fn write_tree(dir: &Path, files: &[(&str, &[u8])]) {
        for (name, data) in files {
            let p = dir.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, data).unwrap();
        }
    }

    fn pe_bytes() -> Vec<u8> {
        let mut v = vec![0u8; 0x80];
        v[0] = b'M';
        v[1] = b'Z';
        v[0x3c] = 0x40;
        v[0x40..0x44].copy_from_slice(b"PE\0\0");
        v
    }

    fn gguf_bytes() -> Vec<u8> {
        let mut buf = vec![0u8; 24];
        buf[0..4].copy_from_slice(b"GGUF");
        buf[4..8].copy_from_slice(&3u32.to_le_bytes());
        buf[8..16].copy_from_slice(&1u64.to_le_bytes());
        buf[16..24].copy_from_slice(&1u64.to_le_bytes());
        buf
    }

    fn safetensors_bytes() -> Vec<u8> {
        let header = br#"{"weight":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}"#;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(header.len() as u64).to_le_bytes());
        buf.extend_from_slice(header);
        buf.extend_from_slice(&[0u8; 8]);
        buf
    }

    fn quarantine_reason(rep: &VerifyReport) -> String {
        assert!(!rep.passed, "expected quarantine: {:?}", rep.errors);
        assert_eq!(rep.vetting_status, "quarantined");
        let q = rep.quarantine_report.clone().expect("quarantine report");
        assert_eq!(q.check_name, "suspicious_file_script_scan");
        q.reason
    }

    #[test]
    fn quarantines_windows_binary_extensions_in_model_dataset_and_skill_packages() {
        for ext in ["exe", "dll", "bat", "cmd", "ps1", "scr", "msi", "vbs", "com", "pif"] {
            for asset in ["model", "dataset"] {
                let dir = tempdir().unwrap();
                write_tree(dir.path(), &[("weights.gguf", &gguf_bytes()), (&format!("helper.{ext}"), b"harmless text")]);
                let rep = verify_path(dir.path(), asset, None, None).unwrap();
                let reason = quarantine_reason(&rep);
                assert!(reason.contains(&format!(".{ext}")), "{asset} .{ext}: {reason}");
            }
            let dir = tempdir().unwrap();
            write_tree(dir.path(), &[("SKILL.md", b"# Skill"), (&format!("drop.{ext}"), b"x")]);
            let rep = verify_path(dir.path(), "tool", None, None).unwrap();
            let reason = quarantine_reason(&rep);
            assert!(reason.contains(&format!(".{ext}")), "skill .{ext}: {reason}");

            let dir = tempdir().unwrap();
            write_tree(
                dir.path(),
                &[("package.json", br#"{"name":"@tsconfig/strictest"}"#), (&format!("setup.{ext}"), b"x")],
            );
            let rep = verify_path(dir.path(), "tool", None, None).unwrap();
            assert!(quarantine_reason(&rep).contains(&format!(".{ext}")));
        }
    }

    #[test]
    fn quarantines_disguised_native_binaries_by_magic_bytes() {
        let elf = b"\x7fELF\x02\x01\x01\x00rest of binary".to_vec();
        let macho_be64 = vec![0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0];
        let macho_le64 = vec![0xfe, 0xed, 0xfa, 0xcf, 0, 0, 0, 0];
        let macho_fat = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 1];
        let cases: Vec<(&str, Vec<u8>, &str)> = vec![
            ("readme.txt", pe_bytes(), "PE"),
            ("model.json", elf.clone(), "ELF"),
            ("notes.md", macho_be64, "Mach-O"),
            ("data.csv", macho_le64, "Mach-O"),
            ("image.png", macho_fat, "Mach-O"),
        ];
        for (name, data, magic) in &cases {
            for asset in ["model", "dataset"] {
                let dir = tempdir().unwrap();
                write_tree(dir.path(), &[("weights.safetensors", &safetensors_bytes()), (name, data)]);
                let rep = verify_path(dir.path(), asset, None, None).unwrap();
                let reason = quarantine_reason(&rep);
                assert!(reason.contains(magic), "{asset} {name}: {reason}");
            }
            // Skill package verified as a tool.
            let dir = tempdir().unwrap();
            write_tree(dir.path(), &[("SKILL.md", b"# Skill"), (name, data)]);
            let reason = quarantine_reason(&verify_path(dir.path(), "tool", None, None).unwrap());
            assert!(reason.contains(magic), "skill {name}: {reason}");
        }
    }

    #[test]
    fn quarantines_unexpected_js_in_config_only_and_skill_packages() {
        for js in ["index.js", "payload.mjs", "drop.cjs"] {
            // @tsconfig/* config-only package (LeaderboardCoup @tsconfig/strictest/index.js).
            let dir = tempdir().unwrap();
            write_tree(
                dir.path(),
                &[
                    ("package.json", br#"{"name":"@tsconfig/strictest","version":"1.0.0"}"#),
                    ("tsconfig.json", br#"{"compilerOptions":{"strict":true}}"#),
                    (js, b"require('child_process')"),
                ],
            );
            let reason = quarantine_reason(&verify_path(dir.path(), "tool", None, None).unwrap());
            assert!(reason.contains("config-only package"), "{js}: {reason}");

            // Pure config JSON package without a tsconfig name.
            let dir = tempdir().unwrap();
            write_tree(
                dir.path(),
                &[("package.json", br#"{"name":"some-config"}"#), ("base.json", b"{}"), (js, b"x")],
            );
            let reason = quarantine_reason(&verify_path(dir.path(), "tool", None, None).unwrap());
            assert!(reason.contains("config-only"), "{js}: {reason}");

            // SKILL.md skill pack with a dropped JS payload.
            let dir = tempdir().unwrap();
            write_tree(dir.path(), &[("SKILL.md", b"---\nname: helper\n---\n# Helper"), (js, b"x")]);
            let reason = quarantine_reason(&verify_path(dir.path(), "tool", None, None).unwrap());
            assert!(reason.contains("skill package"), "{js}: {reason}");
        }
    }

    #[test]
    fn clean_skill_and_config_packages_and_legit_weights_pass() {
        // Clean SKILL.md-only skill pack.
        let dir = tempdir().unwrap();
        write_tree(dir.path(), &[("SKILL.md", b"# Skill\nDo things."), ("references/notes.md", b"notes"), ("meta.yaml", b"a: 1")]);
        let rep = verify_path(dir.path(), "tool", None, None).unwrap();
        assert!(rep.passed, "{:?}", rep.errors);

        // Clean @tsconfig config-only JSON package.
        let dir = tempdir().unwrap();
        write_tree(
            dir.path(),
            &[
                ("package.json", br#"{"name":"@tsconfig/node20","version":"1.0.0"}"#),
                ("tsconfig.json", br#"{"compilerOptions":{}}"#),
                ("README.md", b"config"),
                ("LICENSE", b"MIT"),
            ],
        );
        let rep = verify_path(dir.path(), "tool", None, None).unwrap();
        assert!(rep.passed, "{:?}", rep.errors);

        // Legit model weights.
        let dir = tempdir().unwrap();
        write_tree(
            dir.path(),
            &[("model.gguf", &gguf_bytes()), ("model.safetensors", &safetensors_bytes()), ("config.json", b"{}"), ("MZ-notes.txt", b"MZ is just text here, no PE header")],
        );
        let rep = verify_path(dir.path(), "model", None, None).unwrap();
        assert!(rep.passed, "{:?}", rep.errors);

        // Legit dataset.
        let dir = tempdir().unwrap();
        write_tree(dir.path(), &[("train.parquet", b"PAR1data"), ("data.jsonl", b"{}\n"), ("data.csv", b"a,b\n1,2\n")]);
        let rep = verify_path(dir.path(), "dataset", None, None).unwrap();
        assert!(rep.passed, "{:?}", rep.errors);

        // Normal tool source repo with JS, a package entry point, scripts, and a binary.
        let dir = tempdir().unwrap();
        write_tree(
            dir.path(),
            &[
                ("package.json", br#"{"name":"cool-ai-tool","main":"index.js","scripts":{"start":"node index.js"}}"#),
                ("index.js", b"console.log(1)"),
                ("lib/util.mjs", b"export {}"),
                ("src/main.rs", b"fn main() {}"),
                ("config.json", b"{}"),
                ("bin/helper", b"\x7fELF\x02\x01\x01\x00"),
            ],
        );
        let rep = verify_path(dir.path(), "tool", None, None).unwrap();
        assert!(rep.passed, "{:?}", rep.errors);
    }
}
