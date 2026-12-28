//! Shared metadata helpers for the Pirate Face and ModelScope adapters.
use crate::adapters::CatalogBundle;
use crate::db::{CatalogItem, VariantRecord};
use crate::error::{OmogError, Result};
use serde_json::Value;
use std::time::Duration;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(7);
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

pub fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|x| !x.is_empty())
}

pub fn n(v: &Value, key: &str) -> u64 {
    match v.get(key) {
        Some(Value::Number(x)) => x.as_u64().unwrap_or(0),
        Some(Value::String(x)) => x.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

pub fn count(v: &Value, key: &str) -> u32 {
    u32::try_from(n(v, key)).unwrap_or(u32::MAX)
}

pub fn truthy(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(x)) => !x.is_empty() && !matches!(x.as_str(), "false" | "0" | "none"),
        Some(Value::Number(x)) => x.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

pub fn parse(body: &str, hub: &str) -> Result<Value> {
    serde_json::from_str(body).map_err(|e| OmogError::Http(format!("{hub} parse: {e}")))
}

pub fn encode(input: &str) -> String {
    let mut out = String::new();
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn encode_path(input: &str) -> String {
    input.split('/').map(encode).collect::<Vec<_>>().join("/")
}

pub fn valid_repo(repo: &str) -> bool {
    let parts: Vec<&str> = repo.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && *p != "."
                && *p != ".."
                && !p.chars().any(|c| c.is_control() || matches!(c, '\\' | '?' | '#' | ','))
        })
}

pub fn safe_file(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

pub fn is_pickle(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [".pkl", ".pickle", ".pt", ".pth", ".ckpt", ".bin"].iter().any(|e| p.ends_with(e))
}

pub fn kind_filter(item_type: Option<&str>) -> Option<&'static str> {
    match item_type.map(str::to_ascii_lowercase).as_deref() {
        Some("model" | "models" | "weight") => Some("model"),
        Some("dataset" | "datasets") => Some("dataset"),
        Some("tool" | "tools") => Some("tool"),
        _ => None,
    }
}

pub fn client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout.min(Duration::from_secs(4)))
        .user_agent(concat!("omog/", env!("CARGO_PKG_VERSION"), " (read-only-indexer)"))
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))
}

pub async fn get(client: &reqwest::Client, url: &str) -> Result<String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| OmogError::Http(e.to_string()))? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(OmogError::Http("hub response exceeded size limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|e| OmogError::Http(e.to_string()))
}

pub struct Meta<'a> {
    pub hub: &'static str,
    pub repo: &'a str,
    pub kind: &'a str,
    pub category: String,
    pub revision: String,
    pub summary: String,
    pub license: String,
    pub formats: Vec<String>,
    pub tags: Vec<String>,
    pub released: String,
    pub likes: u32,
    pub size: u64,
    pub seeds: u32,
    pub leechers: u32,
    pub files: Vec<String>,
    pub pickle: bool,
    pub gated: bool,
    pub variant_id: String,
    pub v1: Option<String>,
    pub v2: Option<String>,
    pub download: String,
    pub webseeds: Vec<String>,
    pub trust: Value,
}

pub fn build(m: Meta<'_>) -> CatalogBundle {
    let (org, name) = m.repo.split_once('/').unwrap_or((m.hub, m.repo));
    let id = format!("{}:{}", m.kind, m.repo);
    let quant = if m.kind == "model" {
        crate::quant::parse_quant_label(name).map(|q| q.label)
    } else {
        None
    };
    let (vram, kv) = if m.kind == "model" && m.size > 0 {
        crate::quant::estimate_vram_and_kv(m.size, quant.as_deref())
    } else {
        (0.0, 0.0)
    };
    let mut badges = Vec::new();
    if m.hub == "modelscope" {
        badges.push("upstream-release-only".to_string());
    }
    if m.seeds > 0 {
        badges.push("swarm-seeded".into());
    }
    if m.seeds > 0 && m.seeds < 5 {
        badges.push("endangered".into());
    }
    if m.pickle {
        badges.push("⚠ pickle files".into());
    }
    if m.gated {
        badges.push("terms-gated".into());
    }
    let v2_only = m.v1.is_none() && m.v2.is_some();
    if v2_only {
        badges.push("v2-only-unsupported".into());
    }
    let unknown_license = m.license.eq_ignore_ascii_case("unknown") || m.license.is_empty();
    // Catalog listing flags only; every download still passes through the vetting gate.
    let vetted = !m.pickle && !m.gated && !unknown_license;
    let mut tags = vec![m.hub.to_string()];
    for t in m.tags {
        if !tags.contains(&t) {
            tags.push(t);
        }
    }
    let mut item_badges = badges.clone();
    item_badges.push(format!("hub:{}", m.hub));
    let json = |v: &Vec<String>| serde_json::to_string(v).unwrap_or_else(|_| "[]".into());
    let trust_source = if m.hub == "modelscope" { "unverified" } else { "indexer_key" };
    CatalogBundle {
        item: CatalogItem {
            id: id.clone(),
            item_type: m.kind.into(),
            slug: m.repo.to_lowercase().replace('/', "-"),
            org: org.into(),
            name: name.into(),
            category: m.category,
            repo_id: m.repo.into(),
            version: m.revision.chars().take(12).collect(),
            revision: m.revision,
            family: m.hub.into(),
            summary: m.summary,
            license: m.license,
            platforms_json: r#"["linux-x86_64","vulkan","rocm"]"#.into(),
            formats_json: json(&m.formats),
            packages_json: "[]".into(),
            upstream_status: "active".into(),
            trust_source: trust_source.into(),
            badges_json: json(&item_badges),
            tags_json: json(&tags),
            source_adapter: m.hub.into(),
            release_ts: m.released,
            min_vram_gb: vram,
            vetting_status: if vetted { "vetted" } else { "unvetted" }.into(),
            likes: if m.hub == "modelscope" { 0 } else { m.likes },
            hf_likes: if m.hub == "modelscope" { m.likes } else { 0 },
            trending_score: 0.0,
            seeders: m.seeds,
        },
        variants: vec![VariantRecord {
            id: m.variant_id,
            item_id: id,
            infohash_v1: m.v1,
            infohash_v2: m.v2,
            quant_label: quant,
            files_json: json(&m.files),
            size_bytes: m.size.min(i64::MAX as u64),
            est_vram_gb: vram,
            est_kv_gb_per_8k: kv,
            magnet_uri: m.download,
            magnet_v2_only: v2_only,
            seeds: m.seeds,
            leechers: m.leechers,
            has_pickle: m.pickle,
            terms_gated: m.gated,
            terms_accepted_at: None,
            trust_source: trust_source.into(),
            packing_version: None,
            webseeds_json: json(&m.webseeds),
            badges_json: json(&badges),
            trust_json: m.trust.to_string(),
        }],
    }
}

#[cfg(test)]
pub mod test_server {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Local HTTP server; handler returns (status, body, delay in ms).
    pub async fn serve<F>(handler: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(&str) -> (u16, String, u64) + Send + Sync + 'static,
    {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handler = std::sync::Arc::new(handler);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 2048];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(k) => buf.extend_from_slice(&tmp[..k]),
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let (status, body, delay) = handler(&path);
                    if delay > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    }
                    let resp = format!(
                        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        (base, task)
    }
}
