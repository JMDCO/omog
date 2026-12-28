//! Release watcher and explicit, checksum-verified self-updates.
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::ffi::CString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use crate::daemon::AppState;

pub const DEFAULT_API_URL: &str = "https://api.github.com/repos/JMDCO/omog/releases?per_page=10";
pub const CHECK_INTERVAL: Duration = Duration::from_secs(21600);
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_ARCHIVE: usize = 256 * 1024 * 1024;
const MAX_BINARY: u64 = 256 * 1024 * 1024;

type UResult<T> = std::result::Result<T, String>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<String>,
}

fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

impl Version {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.strip_prefix('v').unwrap_or(raw);
        let (s, build) = match s.split_once('+') {
            Some((a, b)) => (a, Some(b)),
            None => (s, None),
        };
        let valid_id = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
        if let Some(b) = build
            && !b.split('.').all(valid_id)
        {
            return None;
        }
        let (core, pre) = match s.split_once('-') {
            Some((a, b)) => {
                let ids: Vec<String> = b.split('.').map(str::to_string).collect();
                for id in &ids {
                    if !valid_id(id) || (is_numeric(id) && id.len() > 1 && id.starts_with('0')) {
                        return None;
                    }
                }
                (a, ids)
            }
            None => (s, Vec::new()),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        let mut nums = [0u64; 3];
        for (i, p) in parts.iter().enumerate() {
            if !is_numeric(p) || (p.len() > 1 && p.starts_with('0')) {
                return None;
            }
            nums[i] = p.parse().ok()?;
        }
        Some(Self { major: nums[0], minor: nums[1], patch: nums[2], pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let core = (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if core != Ordering::Equal {
            return core;
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                    let ord = match (is_numeric(a), is_numeric(b)) {
                        (true, true) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
                        (true, false) => Ordering::Less,
                        (false, true) => Ordering::Greater,
                        (false, false) => a.cmp(b),
                    };
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

pub fn select_release(data: &[u8]) -> UResult<Option<Release>> {
    let releases: Vec<Release> =
        serde_json::from_slice(data).map_err(|e| format!("Invalid GitHub releases response: {e}"))?;
    let mut best: Option<(Version, Release)> = None;
    for r in releases {
        if r.draft {
            continue;
        }
        let Some(v) = Version::parse(&r.tag_name) else {
            continue;
        };
        if best.as_ref().is_none_or(|(b, _)| v > *b) {
            best = Some((v, r));
        }
    }
    Ok(best.map(|(_, r)| r))
}

pub fn matching_assets(r: &Release, os: &str, arch: &str) -> Option<(Asset, Asset)> {
    if os != "linux" || arch != "x86_64" {
        return None;
    }
    let name = format!("omog-{}-linux-x86_64.tar.gz", r.tag_name);
    let archive = r.assets.iter().find(|a| a.name == name)?;
    let checksum = r.assets.iter().find(|a| a.name == format!("{name}.sha256"))?;
    Some((archive.clone(), checksum.clone()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    SelfUpdate,
    PkexecUpdate,
    Manual,
}

impl InstallMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfUpdate => "self_update",
            Self::PkexecUpdate => "pkexec_update",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InstallEnv {
    pub has_assets: bool,
    pub writable: bool,
    pub package_managed: bool,
    pub pkexec: bool,
    pub desktop: bool,
}

pub fn detect_install_mode(e: InstallEnv) -> InstallMode {
    if !e.has_assets || e.package_managed {
        InstallMode::Manual
    } else if e.writable {
        InstallMode::SelfUpdate
    } else if e.pkexec && e.desktop {
        InstallMode::PkexecUpdate
    } else {
        InstallMode::Manual
    }
}

fn dir_writable(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = CString::new(parent.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: c is a valid NUL-terminated path for the duration of the call.
        unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::W_OK | libc::X_OK, libc::AT_EACCESS) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
        false
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            p.is_file()
        }
    })
}

fn env_present(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn is_package_managed(exe: &Path) -> bool {
    let fixed = ["/nix/store/", "/snap/", "/var/lib/snapd/", "/app/", "/var/lib/flatpak/", "/usr/lib/"];
    if fixed.iter().any(|p| exe.starts_with(p)) {
        return true;
    }
    let system = ["/usr/", "/bin/", "/sbin/", "/opt/"].iter().any(|p| exe.starts_with(p));
    if !system {
        return false;
    }
    let queries: [(&str, &[&str]); 3] = [
        ("pacman", &["-Qqo"]),
        ("dpkg-query", &["-S"]),
        ("rpm", &["-qf"]),
    ];
    for (cmd, args) in queries {
        if let Some(bin) = find_in_path(cmd) {
            let owned = std::process::Command::new(bin)
                .args(args)
                .arg(exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if owned {
                return true;
            }
        }
    }
    false
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"/._-+:@%".contains(&c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

pub fn update_command(r: Option<&Release>, exe: &Path, mode: InstallMode, package_managed: bool) -> String {
    if package_managed {
        if exe.starts_with("/nix/store") {
            return "nix profile upgrade omog".to_string();
        }
        if exe.starts_with("/snap") || exe.starts_with("/var/lib/snapd") {
            return "sudo snap refresh omog".to_string();
        }
        if exe.starts_with("/app") || exe.starts_with("/var/lib/flatpak") {
            return "flatpak update".to_string();
        }
        if find_in_path("pacman").is_some() {
            return "sudo pacman -Syu".to_string();
        }
        if find_in_path("dpkg-query").is_some() {
            return "sudo apt-get update && sudo apt-get install --only-upgrade omog".to_string();
        }
        if find_in_path("rpm").is_some() {
            return "sudo dnf upgrade omog".to_string();
        }
        return "omog --version".to_string();
    }
    let Some(r) = r else {
        return "curl -fsSL https://raw.githubusercontent.com/JMDCO/omog/main/scripts/install.sh | bash".to_string();
    };
    let Some((archive, checksum)) = matching_assets(r, std::env::consts::OS, std::env::consts::ARCH) else {
        return format!(
            "git clone --branch {} https://github.com/JMDCO/omog.git omog-update && cd omog-update && cargo build --release --locked",
            shell_quote(&r.tag_name)
        );
    };
    let sudo = if mode == InstallMode::SelfUpdate || (mode == InstallMode::Manual && dir_writable(exe)) {
        ""
    } else {
        "sudo "
    };
    let inner = format!("omog-{}-linux-x86_64/omog", r.tag_name);
    format!(
        "( set -e; d=$(mktemp -d); trap 'rm -rf \"$d\"' EXIT; cd \"$d\"; curl -fsSLO {}; curl -fsSLO {}; sha256sum -c {}; tar -xzf {} {}; {sudo}install -m 0755 {} {} )",
        shell_quote(&archive.browser_download_url),
        shell_quote(&checksum.browser_download_url),
        shell_quote(&checksum.name),
        shell_quote(&archive.name),
        shell_quote(&inner),
        shell_quote(&inner),
        shell_quote(&exe.to_string_lossy()),
    )
}

pub fn verify_sha256(data: &[u8], checksum: &[u8], archive_name: &str) -> UResult<String> {
    let text = std::str::from_utf8(checksum).map_err(|_| "Checksum file is not valid UTF-8".to_string())?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() != 1 {
        return Err("Checksum file must contain exactly one SHA-256 entry".into());
    }
    let line = lines[0].trim();
    let mut parts = line.splitn(2, char::is_whitespace);
    let expected = parts.next().unwrap_or("");
    if expected.len() != 64 || !expected.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Checksum file does not contain a valid SHA-256 digest".into());
    }
    if let Some(rest) = parts.next() {
        let rest = rest.trim_start();
        let file = rest.strip_prefix('*').unwrap_or(rest);
        if file != archive_name {
            return Err(format!("Checksum file refers to a different file than {archive_name}"));
        }
    }
    let actual = hex::encode(Sha256::digest(data));
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("SHA-256 mismatch: the downloaded update was rejected and the installed binary was not changed".into());
    }
    Ok(actual)
}

fn cstr(bytes: &[u8]) -> UResult<String> {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8(bytes[..end].to_vec()).map_err(|_| "Archive contains an invalid file name".into())
}

fn tar_size(field: &[u8]) -> UResult<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        return Err("Unsupported tar entry size".into());
    }
    let s = cstr(field)?;
    let s = s.trim();
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|_| "Invalid tar entry size".into())
}

/// Extract only the expected regular omog binary; never unpack arbitrary archive paths.
pub fn extract_binary(archive: &[u8], tag: &str, dest: &Path) -> UResult<()> {
    let mut gz = flate2::read::GzDecoder::new(archive);
    let expected = format!("omog-{tag}-linux-x86_64/omog");
    let mut found = false;
    let mut long_name: Option<String> = None;
    let mut total: u64 = 0;
    loop {
        let mut h = [0u8; 512];
        gz.read_exact(&mut h).map_err(|e| format!("Could not read update archive: {e}"))?;
        if h.iter().all(|b| *b == 0) {
            break;
        }
        let stored = tar_size(&h[148..156])?;
        let sum: u64 = h
            .iter()
            .enumerate()
            .map(|(i, b)| if (148..156).contains(&i) { 32 } else { u64::from(*b) })
            .sum();
        if stored != sum {
            return Err("Update archive has a corrupt tar header".into());
        }
        let size = tar_size(&h[124..136])?;
        total = total.saturating_add(size);
        if total > MAX_BINARY * 2 {
            return Err("Update archive is too large".into());
        }
        let kind = h[156];
        let mut name = cstr(&h[0..100])?;
        if &h[257..262] == b"ustar" {
            let prefix = cstr(&h[345..500])?;
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        let padded = size.div_ceil(512) * 512;
        if matches!(kind, b'L' | b'x' | b'g') {
            if size > 1024 * 1024 {
                return Err("Update archive metadata is too large".into());
            }
            let mut data = vec![0u8; padded as usize];
            gz.read_exact(&mut data).map_err(|e| format!("Could not read update archive: {e}"))?;
            data.truncate(size as usize);
            if kind == b'L' {
                long_name = Some(cstr(&data)?);
            } else if kind == b'x' {
                let meta = String::from_utf8_lossy(&data);
                for line in meta.lines() {
                    if let Some((_, kv)) = line.split_once(' ')
                        && let Some(p) = kv.strip_prefix("path=")
                    {
                        long_name = Some(p.to_string());
                    }
                }
            }
            continue;
        }
        if let Some(n) = long_name.take() {
            name = n;
        }
        let normalized = name.strip_prefix("./").unwrap_or(&name);
        if normalized.starts_with('/') || normalized.split('/').any(|p| p == "..") {
            return Err("Update archive contains an unsafe path".into());
        }
        if normalized == expected || normalized == "omog" {
            if found {
                return Err("Update archive contains more than one omog binary".into());
            }
            if kind != b'0' && kind != 0 {
                return Err("The omog entry in the update archive is not a regular file".into());
            }
            if size == 0 || size > MAX_BINARY {
                return Err("The omog binary in the update archive has an invalid size".into());
            }
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dest)
                .map_err(|e| format!("Could not create extracted binary: {e}"))?;
            let copied = std::io::copy(&mut (&mut gz).take(size), &mut out)
                .map_err(|e| format!("Could not extract update: {e}"))?;
            if copied != size {
                return Err("Update archive ended unexpectedly".into());
            }
            out.sync_all().map_err(|e| e.to_string())?;
            set_executable(dest)?;
            found = true;
        } else {
            let skipped = std::io::copy(&mut (&mut gz).take(size), &mut std::io::sink())
                .map_err(|e| format!("Could not read update archive: {e}"))?;
            if skipped != size {
                return Err("Update archive ended unexpectedly".into());
            }
        }
        let pad = padded - size;
        let skipped = std::io::copy(&mut (&mut gz).take(pad), &mut std::io::sink()).map_err(|e| e.to_string())?;
        if skipped != pad {
            return Err("Update archive ended unexpectedly".into());
        }
    }
    // Read through the gzip trailer so a corrupt compressed stream is rejected.
    std::io::copy(&mut gz.take(1024 * 1024), &mut std::io::sink())
        .map_err(|e| format!("Could not read update archive: {e}"))?;
    if !found {
        return Err("Update archive does not contain the omog binary".into());
    }
    Ok(())
}

fn set_executable(path: &Path) -> UResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

async fn sanity_check(binary: &Path, tag: &str) -> UResult<()> {
    let mut attempts = 0;
    let output = loop {
        let mut cmd = tokio::process::Command::new(binary);
        cmd.arg("--version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(Duration::from_secs(10), cmd.output()).await {
            Err(_) => return Err("The downloaded omog binary timed out during its version check".into()),
            Ok(Err(e)) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 5 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Ok(Err(e)) => return Err(format!("Could not run the downloaded omog binary: {e}")),
            Ok(Ok(out)) => break out,
        }
    };
    if !output.status.success() {
        return Err("The downloaded omog binary failed its version check".into());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let expected = format!("omog {}", tag.strip_prefix('v').unwrap_or(tag));
    if stdout.trim() != expected {
        return Err(format!(
            "The downloaded binary reported '{}', expected '{expected}'",
            stdout.trim()
        ));
    }
    Ok(())
}

pub fn atomic_swap(staged: &Path, target: &Path) -> UResult<()> {
    let parent = target.parent().ok_or("Installed binary has no parent directory")?;
    let name = target
        .file_name()
        .ok_or("Installed binary has no file name")?
        .to_string_lossy();
    let next = parent.join(format!("{name}.new.{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&next)
        .map_err(|e| format!("Could not stage update beside the installed binary: {e}"))?;
    let result = (|| -> UResult<()> {
        let mut src = std::fs::File::open(staged).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = src.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
        set_executable(&next)?;
        file.sync_all().map_err(|e| e.to_string())?;
        std::fs::rename(&next, target).map_err(|e| format!("Could not replace installed binary: {e}"))?;
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    result
}

#[derive(Debug, Clone)]
struct Source {
    api_url: String,
    custom: bool,
}

impl Source {
    fn same_custom_origin(&self, u: &Url) -> bool {
        Url::parse(&self.api_url).is_ok_and(|base| {
            matches!(u.scheme(), "http" | "https") && u.origin() == base.origin()
        })
    }

    fn asset_allowed(&self, raw: &str, tag: &str, name: &str) -> bool {
        let Ok(u) = Url::parse(raw) else {
            return false;
        };
        if !u.username().is_empty() || u.password().is_some() || u.fragment().is_some() {
            return false;
        }
        if self.custom {
            return self.same_custom_origin(&u);
        }
        raw == format!("https://github.com/JMDCO/omog/releases/download/{tag}/{name}")
    }

    fn redirect_allowed(&self, u: &Url) -> bool {
        if !u.username().is_empty() || u.password().is_some() {
            return false;
        }
        if self.custom {
            return self.same_custom_origin(u);
        }
        if u.scheme() != "https" || u.port().is_some() {
            return false;
        }
        match u.host_str() {
            Some("github.com") => u.path().starts_with("/JMDCO/omog/releases/download/"),
            Some("api.github.com") => u.path().starts_with("/repos/JMDCO/omog/"),
            Some(
                "objects.githubusercontent.com"
                | "release-assets.githubusercontent.com"
                | "github-releases.githubusercontent.com",
            ) => true,
            _ => false,
        }
    }
}

struct Inner {
    etag: Option<String>,
    latest: Option<Release>,
    state: &'static str,
    error: Option<String>,
    last_checked_at: Option<String>,
}

pub struct Updater {
    source: Source,
    client: Option<reqwest::Client>,
    exe: Option<PathBuf>,
    package_managed: OnceLock<bool>,
    inner: Mutex<Inner>,
    check_lock: tokio::sync::Mutex<()>,
    applying: AtomicBool,
    pub changed: tokio::sync::Notify,
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

fn is_newer(r: &Release) -> bool {
    match (Version::parse(&r.tag_name), Version::parse(CURRENT_VERSION)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

async fn read_limited(resp: &mut reqwest::Response, limit: usize) -> UResult<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > limit as u64) {
        return Err("Update response is too large".into());
    }
    let mut data = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Could not download update data: {}", e.without_url()))?
    {
        if data.len().saturating_add(chunk.len()) > limit {
            return Err("Update response is too large".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

impl Updater {
    pub fn new() -> Self {
        let custom = std::env::var("OMOG_UPDATE_API_URL").ok().filter(|v| !v.trim().is_empty());
        let source = match custom {
            Some(api_url) => Source { api_url, custom: true },
            None => Source { api_url: DEFAULT_API_URL.to_string(), custom: false },
        };
        Self::with_source(source, std::env::current_exe().ok())
    }

    fn with_source(source: Source, exe: Option<PathBuf>) -> Self {
        let redirect_source = source.clone();
        let mut builder = reqwest::Client::builder()
            .user_agent(format!("omog/{CURRENT_VERSION}"))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 5 {
                    attempt.error("Too many update redirects")
                } else if redirect_source.redirect_allowed(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.error("Update redirect to an unexpected origin was blocked")
                }
            }));
        if source.custom {
            builder = builder.no_proxy();
        }
        Self {
            source,
            client: builder.build().ok(),
            exe,
            package_managed: OnceLock::new(),
            inner: Mutex::new(Inner {
                etag: None,
                latest: None,
                state: "idle",
                error: None,
                last_checked_at: None,
            }),
            check_lock: tokio::sync::Mutex::new(()),
            applying: AtomicBool::new(false),
            changed: tokio::sync::Notify::new(),
        }
    }

    pub fn has_custom_source(&self) -> bool {
        self.source.custom
    }

    fn package_managed(&self) -> bool {
        *self
            .package_managed
            .get_or_init(|| self.exe.as_deref().is_some_and(is_package_managed))
    }

    fn mode(&self, release: Option<&Release>) -> InstallMode {
        let Some(exe) = self.exe.as_deref() else {
            return InstallMode::Manual;
        };
        let has_assets = release.is_some_and(|r| {
            matching_assets(r, std::env::consts::OS, std::env::consts::ARCH).is_some_and(|(a, c)| {
                self.source.asset_allowed(&a.browser_download_url, &r.tag_name, &a.name)
                    && self.source.asset_allowed(&c.browser_download_url, &r.tag_name, &c.name)
            })
        });
        detect_install_mode(InstallEnv {
            has_assets,
            writable: dir_writable(exe),
            package_managed: self.package_managed(),
            pkexec: find_in_path("pkexec").is_some(),
            desktop: env_present("DISPLAY") || env_present("WAYLAND_DISPLAY"),
        })
    }

    fn set_state(&self, state: &'static str) {
        lock(&self.inner).state = state;
    }

    pub fn status(&self, enabled: bool) -> Value {
        let (latest, state, error, last) = {
            let i = lock(&self.inner);
            (i.latest.clone(), i.state, i.error.clone(), i.last_checked_at.clone())
        };
        let available = latest.as_ref().is_some_and(is_newer);
        let mode = self.mode(latest.as_ref());
        let command = self
            .exe
            .as_deref()
            .map(|exe| update_command(latest.as_ref(), exe, mode, self.package_managed()));
        let release_url = latest.as_ref().map(|r| {
            let fallback = format!("https://github.com/JMDCO/omog/releases/tag/{}", r.tag_name);
            match r.html_url.as_deref() {
                Some(u) if u.starts_with("https://github.com/JMDCO/omog/releases/") => u.to_string(),
                Some(u)
                    if self.source.custom
                        && Url::parse(u).is_ok_and(|a| self.source.same_custom_origin(&a)) =>
                {
                    u.to_string()
                }
                _ => fallback,
            }
        });
        json!({
            "enabled": enabled,
            "current_version": CURRENT_VERSION,
            "latest_version": latest.as_ref().map(|r| r.tag_name.clone()),
            "update_available": available,
            "release_url": release_url,
            "release_name": latest.as_ref().map(|r| r.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| r.tag_name.clone())),
            "release_notes": latest.as_ref().and_then(|r| r.body.clone()),
            "published_at": latest.as_ref().and_then(|r| r.published_at.clone()),
            "install_mode": mode.as_str(),
            "package_managed": self.package_managed(),
            "update_command": command,
            "state": state,
            "error": error,
            "last_checked_at": last,
        })
    }

    async fn download(&self, url: &str, limit: usize) -> UResult<Vec<u8>> {
        let client = self.client.as_ref().ok_or("Could not create update HTTP client")?;
        let mut resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Update request failed: {}", e.without_url()))?;
        if !resp.status().is_success() {
            return Err(format!("Update server returned HTTP {}", resp.status().as_u16()));
        }
        read_limited(&mut resp, limit).await
    }

    pub async fn check(&self) {
        let _guard = self.check_lock.lock().await;
        let etag = {
            let mut i = lock(&self.inner);
            if self.applying.load(AtomicOrdering::SeqCst) {
                return;
            }
            i.state = "checking";
            i.etag.clone()
        };
        let result = self.fetch_release(etag).await;
        let mut i = lock(&self.inner);
        // An apply may have started while this check was in flight; preserve its state.
        let applying = self.applying.load(AtomicOrdering::SeqCst);
        match result {
            Ok(fetched) => {
                if !applying {
                    if let Some((release, etag)) = fetched {
                        i.latest = release;
                        i.etag = etag;
                    }
                    i.error = None;
                    i.state = if i.latest.as_ref().is_some_and(is_newer) {
                        "idle"
                    } else {
                        "up_to_date"
                    };
                } else if let Some((release, etag)) = fetched {
                    // Keep the cached representation consistent with the ETag for the next check.
                    i.latest = release;
                    i.etag = etag;
                }
                i.last_checked_at = Some(chrono::Utc::now().to_rfc3339());
            }
            Err(e) => {
                tracing::debug!("Update check failed: {e}");
                if !applying {
                    i.error = Some(e);
                    i.state = "error";
                }
            }
        }
    }

    async fn fetch_release(&self, etag: Option<String>) -> UResult<Option<(Option<Release>, Option<String>)>> {
        let client = self.client.as_ref().ok_or("Could not create update HTTP client")?;
        let mut req = client
            .get(&self.source.api_url)
            .header(header::ACCEPT, "application/vnd.github+json")
            .timeout(Duration::from_secs(20));
        if let Some(tag) = &etag {
            req = req.header(header::IF_NONE_MATCH, tag);
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("Could not check for updates: {}", e.without_url()))?;
        let status = resp.status();
        if status == StatusCode::NOT_MODIFIED && etag.is_some() {
            return Ok(None);
        }
        if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
            return Err(format!(
                "GitHub refused the update check or rate-limited it (HTTP {}). Try again later.",
                status.as_u16()
            ));
        }
        if !status.is_success() {
            return Err(format!("Update check returned HTTP {}", status.as_u16()));
        }
        let new_etag = resp
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = read_limited(&mut resp, 4 * 1024 * 1024).await?;
        Ok(Some((select_release(&body)?, new_etag)))
    }

    async fn install(&self, release: &Release) -> UResult<()> {
        let target = self.exe.clone().ok_or("Could not determine the installed Omog binary")?;
        let mode = self.mode(Some(release));
        if mode == InstallMode::Manual {
            return Err("This installation must be updated manually".into());
        }
        let (archive, checksum) = matching_assets(release, std::env::consts::OS, std::env::consts::ARCH)
            .ok_or("This release has no matching Linux x86_64 archive and checksum")?;
        for asset in [&archive, &checksum] {
            if !self.source.asset_allowed(&asset.browser_download_url, &release.tag_name, &asset.name) {
                return Err("Update asset URL does not belong to the expected release".into());
            }
        }
        let tmp = tempfile::Builder::new()
            .prefix("omog-update-")
            .tempdir()
            .map_err(|e| format!("Could not create temporary update directory: {e}"))?;

        self.set_state("downloading");
        let archive_data = self.download(&archive.browser_download_url, MAX_ARCHIVE).await?;
        let checksum_data = self.download(&checksum.browser_download_url, 64 * 1024).await?;
        let archive_path = tmp.path().join(&archive.name);
        let checksum_path = tmp.path().join(&checksum.name);
        tokio::fs::write(&archive_path, &archive_data).await.map_err(|e| e.to_string())?;
        tokio::fs::write(&checksum_path, &checksum_data).await.map_err(|e| e.to_string())?;
        drop(archive_data);

        self.set_state("verifying");
        let binary = tmp.path().join("omog");
        let binary2 = binary.clone();
        let tag = release.tag_name.clone();
        tokio::task::spawn_blocking(move || -> UResult<()> {
            let data = std::fs::read(&archive_path).map_err(|e| e.to_string())?;
            let sum = std::fs::read(&checksum_path).map_err(|e| e.to_string())?;
            verify_sha256(&data, &sum, &archive.name)?;
            extract_binary(&data, &tag, &binary2)
        })
        .await
        .map_err(|e| format!("Update verification task failed: {e}"))??;
        sanity_check(&binary, &release.tag_name).await?;

        self.set_state("installing");
        match self.mode(Some(release)) {
            InstallMode::SelfUpdate => {
                tokio::task::spawn_blocking(move || atomic_swap(&binary, &target))
                    .await
                    .map_err(|e| format!("Update installation task failed: {e}"))??;
            }
            InstallMode::PkexecUpdate => {
                let pkexec = find_in_path("pkexec").ok_or("pkexec is no longer available")?;
                let install = if Path::new("/usr/bin/install").is_file() {
                    "/usr/bin/install"
                } else {
                    "install"
                };
                let output = tokio::process::Command::new(pkexec)
                    .arg(install)
                    .args(["-m", "0755"])
                    .arg(&binary)
                    .arg(&target)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .await
                    .map_err(|e| format!("Could not open the system authorization dialog: {e}"))?;
                if !output.status.success() {
                    return Err(pkexec_error(output.status.code(), &output.stderr));
                }
            }
            InstallMode::Manual => return Err("This installation must be updated manually".into()),
        }
        Ok(())
    }
}

fn pkexec_error(code: Option<i32>, stderr: &[u8]) -> String {
    let detail = String::from_utf8_lossy(stderr);
    if code == Some(126) || detail.to_lowercase().contains("dismissed") {
        "Update canceled: system authorization was dismissed. The installed binary was not changed.".into()
    } else if code == Some(127) {
        "System authorization was not granted. The installed binary was not changed.".into()
    } else {
        let detail = detail.trim();
        if detail.is_empty() {
            "The system could not install the update.".into()
        } else {
            format!("The system could not install the update: {detail}")
        }
    }
}

static PENDING_RESTART: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Determine whether systemd supervises this exact process and will restart it after a clean exit.
/// INVOCATION_ID alone is insufficient because desktop sessions and child processes inherit it.
async fn systemd_will_restart() -> bool {
    if !env_present("INVOCATION_ID") {
        return false;
    }
    let Ok(cgroup) = std::fs::read_to_string("/proc/self/cgroup") else {
        return false;
    };
    let Some((unit, user)) = systemd_unit(&cgroup) else {
        return false;
    };
    let mut cmd = tokio::process::Command::new("systemctl");
    if user {
        cmd.arg("--user");
    }
    cmd.args(["show", "--no-pager", "--property=MainPID,Restart,InvocationID", "--", &unit])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
            .unwrap_or("")
    };
    get("MainPID") == std::process::id().to_string()
        && get("Restart") == "always"
        && Some(get("InvocationID")) == std::env::var("INVOCATION_ID").ok().as_deref()
}

fn systemd_unit(cgroup: &str) -> Option<(String, bool)> {
    for line in cgroup.lines() {
        let path = line.splitn(3, ':').nth(2)?;
        let last = path.rsplit('/').next()?;
        if last.ends_with(".service") {
            return Some((last.to_string(), path.contains("/user@")));
        }
    }
    None
}

/// Called only after the daemon has completed its graceful shutdown.
pub async fn finish_restart() -> crate::error::Result<()> {
    let Some(exe) = lock(&PENDING_RESTART).take() else {
        return Ok(());
    };
    if systemd_will_restart().await {
        tracing::info!("Omog updated; exiting so systemd can restart the service");
        return Ok(());
    }
    tracing::info!("Omog updated; starting the new binary");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&exe)
            .args(std::env::args_os().skip(1))
            .exec();
        Err(crate::error::OmogError::Io(std::io::Error::new(
            err.kind(),
            format!("Could not restart updated Omog at {}: {err}", exe.display()),
        )))
    }
    #[cfg(not(unix))]
    {
        let _ = exe;
        Err(crate::error::OmogError::InvalidArg("Automatic restart is only supported on Unix".into()))
    }
}

fn enabled(st: &AppState) -> bool {
    st.cfg.read().unwrap_or_else(|e| e.into_inner()).check_updates
}

fn error_response(st: &AppState, code: StatusCode, message: impl ToString) -> Response {
    let status = st.updater.status(enabled(st));
    (
        code,
        Json(json!({
            "error": message.to_string(),
            "update_command": status["update_command"],
            "release_url": status["release_url"],
        })),
    )
        .into_response()
}

/// Block cross-site browser requests from triggering checks or binary replacement.
fn same_origin_request(headers: &HeaderMap) -> bool {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(site) = get("sec-fetch-site")
        && site != "same-origin"
        && site != "none"
    {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let Ok(url) = Url::parse(origin) else {
            return false;
        };
        let Some(host) = get("host") else {
            return false;
        };
        let authority = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or("")),
            None => url.host_str().unwrap_or("").to_string(),
        };
        if !authority.eq_ignore_ascii_case(host) {
            return false;
        }
    }
    true
}

pub async fn status_handler(State(st): State<AppState>) -> Response {
    Json(st.updater.status(enabled(&st))).into_response()
}

pub async fn check_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !same_origin_request(&headers) {
        return error_response(&st, StatusCode::FORBIDDEN, "Cross-origin update requests are not allowed");
    }
    st.updater.check().await;
    Json(st.updater.status(enabled(&st))).into_response()
}

pub async fn apply_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !same_origin_request(&headers) {
        return error_response(&st, StatusCode::FORBIDDEN, "Cross-origin update requests are not allowed");
    }
    // A JSON content type forces browsers to preflight cross-origin requests.
    let json_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json")));
    if !json_type {
        return error_response(
            &st,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Updating requires an explicit JSON request",
        );
    }
    if st.shutdown_trigger.is_none() {
        return error_response(&st, StatusCode::SERVICE_UNAVAILABLE, "This Omog process cannot restart itself");
    }
    {
        let mut i = lock(&st.updater.inner);
        if st.updater.applying.swap(true, AtomicOrdering::SeqCst) {
            drop(i);
            return error_response(&st, StatusCode::CONFLICT, "An update is already in progress");
        }
        i.error = None;
        i.state = "downloading";
    }
    let release = lock(&st.updater.inner).latest.clone();
    let Some(release) = release.filter(is_newer) else {
        {
            let mut i = lock(&st.updater.inner);
            i.state = if i.last_checked_at.is_some() { "up_to_date" } else { "idle" };
        }
        st.updater.applying.store(false, AtomicOrdering::SeqCst);
        return error_response(&st, StatusCode::CONFLICT, "No newer Omog release is available");
    };
    if st.updater.mode(Some(&release)) == InstallMode::Manual {
        let msg = "This installation must be updated manually";
        {
            let mut i = lock(&st.updater.inner);
            i.state = "error";
            i.error = Some(msg.into());
        }
        st.updater.applying.store(false, AtomicOrdering::SeqCst);
        return error_response(&st, StatusCode::CONFLICT, msg);
    }

    // Run independently of the HTTP connection so a closed browser cannot interrupt installation.
    let task_state = st.clone();
    let task = tokio::spawn(async move {
        let st = task_state;
        match st.updater.install(&release).await {
            Ok(()) => {
                st.updater.set_state("restarting");
                *lock(&PENDING_RESTART) = st.updater.exe.clone();
                let trigger = st.shutdown_trigger.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    if let Some(t) = trigger {
                        let _ = t.send("installed update");
                    }
                });
                Json(json!({ "status": "restarting", "target_version": release.tag_name })).into_response()
            }
            Err(e) => {
                {
                    let mut i = lock(&st.updater.inner);
                    i.state = "error";
                    i.error = Some(e.clone());
                }
                st.updater.applying.store(false, AtomicOrdering::SeqCst);
                error_response(&st, StatusCode::UNPROCESSABLE_ENTITY, e)
            }
        }
    });
    match task.await {
        Ok(resp) => resp,
        Err(e) => {
            let msg = format!("Update task failed: {e}");
            {
                let mut i = lock(&st.updater.inner);
                i.state = "error";
                i.error = Some(msg.clone());
            }
            st.updater.applying.store(false, AtomicOrdering::SeqCst);
            error_response(&st, StatusCode::INTERNAL_SERVER_ERROR, msg)
        }
    }
}

pub async fn background_loop(st: AppState, mut shutdown: tokio::sync::watch::Receiver<bool>) {
    let mut previous_enabled = enabled(&st);
    let mut next = tokio::time::Instant::now();
    loop {
        if *shutdown.borrow() {
            break;
        }
        let now_enabled = enabled(&st);
        if now_enabled && !previous_enabled {
            next = tokio::time::Instant::now();
        }
        previous_enabled = now_enabled;
        if now_enabled && tokio::time::Instant::now() >= next {
            tokio::select! {
                _ = st.updater.check() => {}
                _ = shutdown.changed() => break,
            }
            next = tokio::time::Instant::now() + CHECK_INTERVAL;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(next), if now_enabled => {}
            _ = st.updater.changed.notified() => {}
            _ = shutdown.changed() => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("invalid version {s}"))
    }

    fn release_json(tag: &str, draft: bool, base: &str) -> Value {
        let name = format!("omog-{tag}-linux-x86_64.tar.gz");
        json!({
            "tag_name": tag,
            "draft": draft,
            "prerelease": tag.contains('-'),
            "html_url": format!("https://github.com/JMDCO/omog/releases/tag/{tag}"),
            "name": format!("Omog {tag}"),
            "body": "Release notes",
            "published_at": "2026-12-27T00:00:00Z",
            "assets": [
                {"name": name, "browser_download_url": format!("{base}/{name}")},
                {"name": format!("{name}.sha256"), "browser_download_url": format!("{base}/{name}.sha256")}
            ]
        })
    }

    fn parse(value: Value) -> Option<Release> {
        select_release(&serde_json::to_vec(&value).unwrap()).unwrap()
    }

    #[test]
    fn semantic_versions_order_prereleases_and_stable() {
        assert!(v("0.1.2-beta") > v("0.1.1-beta"));
        assert!(v("v0.1.1") > v("v0.1.1-beta"));
        assert!(v("0.2.0") > v("0.1.1-beta"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.10") > v("0.1.9"));
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        assert_eq!(v("1.2.3+build.1"), v("1.2.3+build.2"));
        let ordered = [
            "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta",
            "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        for bad in ["", "v", "1", "1.2", "1.2.3.4", "01.2.3", "1.2.3-", "1.2.3-beta..1", "1.2.3-01", "latest", "1.2.x", "1.2.3+"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn releases_ignore_drafts_and_choose_highest_version() {
        let base = "https://github.com/JMDCO/omog/releases/download/test";
        let r = parse(json!([
            release_json("v9.0.0", true, base),
            release_json("v0.1.1", false, base),
            release_json("v0.1.3-beta", false, base),
            release_json("v0.1.2", false, base),
            {"tag_name": "nightly", "draft": false}
        ])).unwrap();
        assert_eq!(r.tag_name, "v0.1.3-beta");
        assert!(r.prerelease);
        assert_eq!(r.body.as_deref(), Some("Release notes"));
        assert_eq!(r.published_at.as_deref(), Some("2026-12-27T00:00:00Z"));
        let stable = parse(json!([release_json("v0.2.0", false, base)])).unwrap();
        assert!(!stable.prerelease);
        assert!(parse(json!([])).is_none());
        assert!(parse(json!([{"tag_name":"v1.0.0","name":null,"body":null,"published_at":null}])).is_some());
        assert!(select_release(br#"{"message":"rate limited"}"#).is_err());
    }

    #[test]
    fn assets_require_matching_platform_archive_and_checksum() {
        let mut r = parse(json!([release_json("v0.1.2-beta", false, "https://example.test")])).unwrap();
        let (a, c) = matching_assets(&r, "linux", "x86_64").unwrap();
        assert_eq!(a.name, "omog-v0.1.2-beta-linux-x86_64.tar.gz");
        assert_eq!(c.name, format!("{}.sha256", a.name));
        assert!(matching_assets(&r, "linux", "aarch64").is_none());
        assert!(matching_assets(&r, "macos", "x86_64").is_none());
        r.assets.pop();
        assert!(matching_assets(&r, "linux", "x86_64").is_none());
        r.assets.clear();
        assert!(matching_assets(&r, "linux", "x86_64").is_none());
    }

    #[test]
    fn asset_urls_are_restricted_to_expected_origin() {
        let official = Source { api_url: DEFAULT_API_URL.into(), custom: false };
        let name = "omog-v0.1.2-beta-linux-x86_64.tar.gz";
        let good = format!("https://github.com/JMDCO/omog/releases/download/v0.1.2-beta/{name}");
        assert!(official.asset_allowed(&good, "v0.1.2-beta", name));
        for bad in [
            format!("http://github.com/JMDCO/omog/releases/download/v0.1.2-beta/{name}"),
            format!("https://github.com/other/omog/releases/download/v0.1.2-beta/{name}"),
            format!("https://github.com.evil.test/JMDCO/omog/releases/download/v0.1.2-beta/{name}"),
            format!("https://github.com/JMDCO/omog/releases/download/v0.1.1-beta/{name}"),
            format!("https://user@github.com/JMDCO/omog/releases/download/v0.1.2-beta/{name}"),
        ] {
            assert!(!official.asset_allowed(&bad, "v0.1.2-beta", name), "{bad}");
        }
        let test = Source { api_url: "http://127.0.0.1:1234/releases".into(), custom: true };
        assert!(test.asset_allowed("http://127.0.0.1:1234/file", "v1.0.0", name));
        assert!(!test.asset_allowed("http://127.0.0.1:1235/file", "v1.0.0", name));
        assert!(!test.asset_allowed(&good, "v0.1.2-beta", name));
        assert!(official.redirect_allowed(&Url::parse("https://release-assets.githubusercontent.com/a").unwrap()));
        assert!(!official.redirect_allowed(&Url::parse("https://evil.test/a").unwrap()));
    }

    fn checksum(data: &[u8], name: &str) -> Vec<u8> {
        format!("{}  {name}\n", hex::encode(Sha256::digest(data))).into_bytes()
    }

    #[test]
    fn sha256_accepts_valid_and_rejects_tampered_data() {
        let name = "omog-v0.1.2-beta-linux-x86_64.tar.gz";
        let data = b"verified release";
        let sum = checksum(data, name);
        assert_eq!(verify_sha256(data, &sum, name).unwrap(), hex::encode(Sha256::digest(data)));
        assert!(verify_sha256(b"tampered release", &sum, name).unwrap_err().contains("mismatch"));
        assert!(verify_sha256(data, &checksum(data, "other.tar.gz"), name).is_err());
        assert!(verify_sha256(data, b"", name).is_err());
        assert!(verify_sha256(data, b"not-a-digest", name).is_err());
        let mut duplicate = sum.clone();
        duplicate.extend_from_slice(&sum);
        assert!(verify_sha256(data, &duplicate, name).is_err());
        let binary = format!("{} *{name}\n", hex::encode(Sha256::digest(data)).to_uppercase());
        assert!(verify_sha256(data, binary.as_bytes(), name).is_ok());
    }

    #[test]
    fn install_modes_cover_all_three_tiers() {
        let base = InstallEnv { has_assets: true, writable: true, ..Default::default() };
        assert_eq!(detect_install_mode(base), InstallMode::SelfUpdate);
        let root = InstallEnv { writable: false, pkexec: true, desktop: true, ..base };
        assert_eq!(detect_install_mode(root), InstallMode::PkexecUpdate);
        assert_eq!(detect_install_mode(InstallEnv { desktop: false, ..root }), InstallMode::Manual);
        assert_eq!(detect_install_mode(InstallEnv { pkexec: false, ..root }), InstallMode::Manual);
        assert_eq!(detect_install_mode(InstallEnv { has_assets: false, ..base }), InstallMode::Manual);
        assert_eq!(detect_install_mode(InstallEnv { package_managed: true, ..base }), InstallMode::Manual);
        assert_eq!(detect_install_mode(InstallEnv { package_managed: true, ..root }), InstallMode::Manual);
        let tmp = tempfile::tempdir().unwrap();
        assert!(dir_writable(&tmp.path().join("omog")));
        assert!(!dir_writable(&tmp.path().join("missing/omog")));
        assert!(is_package_managed(Path::new("/nix/store/example/bin/omog")));
        assert!(!is_package_managed(&tmp.path().join("omog")));
    }

    #[test]
    fn atomic_swap_replaces_binary_with_executable() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("omog");
        let staged = tmp.path().join("staged");
        std::fs::write(&target, b"old binary").unwrap();
        std::fs::write(&staged, b"new binary").unwrap();
        atomic_swap(&staged, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new binary");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert!(!tmp.path().join(format!("omog.new.{}", std::process::id())).exists());
        assert!(atomic_swap(&tmp.path().join("missing"), &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"new binary");
        assert!(!tmp.path().join(format!("omog.new.{}", std::process::id())).exists());
    }

    fn tar_gz(entries: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, data, kind) in entries {
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[100..108].copy_from_slice(b"0000755\0");
            h[108..116].copy_from_slice(b"0000000\0");
            h[116..124].copy_from_slice(b"0000000\0");
            let size = format!("{:011o}\0", data.len());
            h[124..136].copy_from_slice(size.as_bytes());
            h[136..148].copy_from_slice(b"00000000000\0");
            h[148..156].fill(b' ');
            h[156] = *kind;
            h[257..263].copy_from_slice(b"ustar\0");
            h[263..265].copy_from_slice(b"00");
            let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
            let check = format!("{sum:06o}\0 ");
            h[148..156].copy_from_slice(check.as_bytes());
            tar.extend_from_slice(&h);
            tar.extend_from_slice(data);
            tar.resize(tar.len().div_ceil(512) * 512, 0);
        }
        tar.extend_from_slice(&[0u8; 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn extraction_accepts_release_layout_and_rejects_unsafe_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("omog");
        let good = tar_gz(&[
            ("omog-v0.1.2-beta-linux-x86_64/LICENSE", b"license", b'0'),
            ("omog-v0.1.2-beta-linux-x86_64/omog", b"binary", b'0'),
        ]);
        extract_binary(&good, "v0.1.2-beta", &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"binary");
        let link = tar_gz(&[("omog-v0.1.2-beta-linux-x86_64/omog", b"", b'2')]);
        assert!(extract_binary(&link, "v0.1.2-beta", &tmp.path().join("link")).is_err());
        let traversal = tar_gz(&[("../omog", b"binary", b'0')]);
        assert!(extract_binary(&traversal, "v0.1.2-beta", &tmp.path().join("traversal")).is_err());
        let missing = tar_gz(&[("README.md", b"readme", b'0')]);
        assert!(extract_binary(&missing, "v0.1.2-beta", &tmp.path().join("missing")).is_err());
        assert!(extract_binary(b"not gzip", "v0.1.2-beta", &tmp.path().join("bad")).is_err());
    }

    #[test]
    fn config_defaults_update_checks_on_and_preserves_opt_out() {
        let old: crate::config::OmogConfig = toml::from_str("").unwrap();
        assert!(old.check_updates);
        let off: crate::config::OmogConfig = toml::from_str("check_updates = false").unwrap();
        assert!(!off.check_updates);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        off.save(Some(&path)).unwrap();
        assert!(!crate::config::OmogConfig::load(Some(&path)).unwrap().check_updates);
    }

    #[test]
    fn systemd_detection_ignores_desktop_scopes() {
        assert_eq!(
            systemd_unit("0::/user.slice/user-1000.slice/user@1000.service/app.slice/omog.service\n"),
            Some(("omog.service".into(), true))
        );
        assert_eq!(systemd_unit("0::/system.slice/omog.service\n"), Some(("omog.service".into(), false)));
        assert_eq!(systemd_unit("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-terminal.scope\n"), None);
    }

    #[test]
    fn update_requests_reject_cross_origin_browsers() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:7879".parse().unwrap());
        h.insert(header::ORIGIN, "http://127.0.0.1:7879".parse().unwrap());
        assert!(same_origin_request(&h));
        h.insert(header::ORIGIN, "https://evil.test".parse().unwrap());
        assert!(!same_origin_request(&h));
        h.remove(header::ORIGIN);
        h.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(!same_origin_request(&h));
    }

    #[test]
    fn polkit_cancellation_is_reported_clearly() {
        assert!(pkexec_error(Some(126), b"").contains("canceled"));
        assert!(pkexec_error(Some(127), b"Request dismissed").contains("canceled"));
        assert!(pkexec_error(Some(127), b"").contains("not granted"));
    }

    #[tokio::test]
    async fn checker_uses_etag_and_retains_release_on_failure() {
        use axum::routing::get;
        let requests = std::sync::Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let seen = requests.clone();
        let app = axum::Router::new().route("/releases", get(move |headers: HeaderMap| {
            let seen = seen.clone();
            async move {
                let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                let mut seen = lock(&seen);
                seen.push((get("user-agent"), get("if-none-match")));
                match seen.len() {
                    1 => (
                        StatusCode::OK,
                        [(header::ETAG, "\"release-1\"")],
                        Json(json!([release_json("v99.0.0-beta", false, "http://127.0.0.1")])),
                    ).into_response(),
                    2 => StatusCode::NOT_MODIFIED.into_response(),
                    _ => StatusCode::TOO_MANY_REQUESTS.into_response(),
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        let tmp = tempfile::tempdir().unwrap();
        let updater = Updater::with_source(
            Source { api_url: format!("http://{addr}/releases"), custom: true },
            Some(tmp.path().join("omog")),
        );
        updater.check().await;
        assert_eq!(updater.status(true)["latest_version"], "v99.0.0-beta");
        updater.check().await;
        assert_eq!(updater.status(true)["update_available"], true);
        assert!(updater.status(true)["error"].is_null());
        updater.check().await;
        let status = updater.status(false);
        assert_eq!(status["state"], "error");
        assert_eq!(status["enabled"], false);
        assert_eq!(status["latest_version"], "v99.0.0-beta");
        {
            let seen = lock(&requests);
            assert_eq!(seen[0], (format!("omog/{CURRENT_VERSION}"), String::new()));
            assert_eq!(seen[1].1, "\"release-1\"");
        }
        server.abort();
    }
}
