//! ModelScope public, unauthenticated HTTP model and dataset discovery.
use crate::adapters::CatalogBundle;
use crate::adapters::hub_common::*;
use crate::error::{OmogError, Result};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;

pub const MODELSCOPE_BASE: &str = "https://modelscope.cn";

pub fn repo_url(kind: &str, repo: &str) -> String {
    let section = if kind == "dataset" { "datasets" } else { "models" };
    format!("{MODELSCOPE_BASE}/{section}/{}", encode_path(repo))
}

pub fn parse_modelscope(body: &str, kind: &str) -> Result<Vec<CatalogBundle>> {
    let root = parse(body, "modelscope")?;
    if root.get("success").and_then(Value::as_bool) == Some(false) {
        return Err(OmogError::Http("modelscope returned an unsuccessful response".into()));
    }
    let key = if kind == "dataset" { "datasets" } else { "models" };
    let data = root
        .get("data")
        .filter(|d| d.is_object())
        .ok_or_else(|| OmogError::Http("modelscope parse: missing data".into()))?;
    let list = match data.get(key) {
        Some(Value::Array(a)) => a.as_slice(),
        None | Some(Value::Null) if n(data, "total_count") == 0 => &[],
        _ => return Err(OmogError::Http(format!("modelscope parse: missing {key}"))),
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for m in list {
        let Some(repo) = s(m, "id").filter(|r| valid_repo(r)) else { continue };
        if truthy(m, "private") || !seen.insert(repo.to_lowercase()) {
            continue;
        }
        let strings = |k: &str| -> Vec<String> {
            m.get(k)
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        let raw_tags = strings("tags");
        let tasks = strings("tasks");
        let mut formats = Vec::new();
        for t in &raw_tags {
            if let Some(lib) = t.strip_prefix("library:")
                && matches!(lib, "gguf" | "safetensors" | "pytorch" | "onnx" | "mlx" | "parquet" | "csv" | "json")
                && !formats.iter().any(|f| f == lib)
            {
                formats.push(lib.to_string());
            }
        }
        let lower = repo.to_ascii_lowercase();
        if formats.is_empty() && lower.contains("gguf") {
            formats.push("gguf".into());
        }
        let pickle = formats.iter().any(|f| f == "pytorch")
            && !formats.iter().any(|f| matches!(f.as_str(), "safetensors" | "gguf"));
        let gated = truthy(m, "gated") || truthy(m, "login_required");
        let mut tags = tasks.clone();
        for t in raw_tags {
            let tag = t.strip_prefix("custom_tag:").unwrap_or(&t).to_string();
            if !tags.contains(&tag) && tags.len() < 16 {
                tags.push(tag);
            }
        }
        if let Some(display) = s(m, "display_name")
            && !tags.iter().any(|t| t == display)
        {
            tags.push(display.to_string());
        }
        let description = s(m, "description")
            .map(|d| d.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect::<String>());
        let summary = description.unwrap_or_else(|| {
            format!(
                "ModelScope {kind} · {} downloads{}",
                n(m, "downloads"),
                tasks.first().map(|t| format!(" · {t}")).unwrap_or_default()
            )
        });
        let category = if kind == "dataset" {
            "dataset".to_string()
        } else if tasks.iter().any(|t| t.contains("image") || t.contains("video") || t.contains("vision")) {
            "vision".into()
        } else if tasks.iter().any(|t| t.contains("audio") || t.contains("speech") || t.contains("text-to-speech")) {
            "audio".into()
        } else {
            "llm".into()
        };
        let page = repo_url(kind, repo);
        out.push(build(Meta {
            hub: "modelscope",
            repo,
            kind,
            category,
            revision: "master".into(),
            summary,
            license: s(m, "license").unwrap_or("UNKNOWN").into(),
            formats,
            tags,
            released: s(m, "last_modified").or_else(|| s(m, "created_at")).unwrap_or("").into(),
            likes: count(m, "likes"),
            size: n(m, "file_size"),
            seeds: 0,
            leechers: 0,
            files: Vec::new(),
            pickle,
            gated,
            variant_id: format!("ms-{kind}-{repo}"),
            v1: None,
            v2: None,
            download: page.clone(),
            webseeds: Vec::new(),
            trust: json!({"source":"modelscope", "page_url":page, "repo_id":repo, "item_type":kind}),
        }));
    }
    Ok(out)
}

pub async fn search_modelscope(query: &str, item_type: Option<&str>, limit: usize) -> Result<Vec<CatalogBundle>> {
    search_at(MODELSCOPE_BASE, query, item_type, limit, Duration::from_secs(5)).await
}

pub async fn search_at(
    base: &str,
    query: &str,
    item_type: Option<&str>,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<CatalogBundle>> {
    let q: String = query.trim().chars().take(200).collect();
    let filter = kind_filter(item_type);
    if q.is_empty() || limit == 0 || filter == Some("tool") {
        return Ok(Vec::new());
    }
    let client = client(timeout)?;
    let fetch = |kind: &'static str| {
        let client = &client;
        let q = &q;
        async move {
            if filter.is_some_and(|f| f != kind) {
                return Ok(Vec::new());
            }
            let section = if kind == "dataset" { "datasets" } else { "models" };
            let url = format!(
                "{base}/openapi/v1/{section}?search={}&page_number=1&page_size={}",
                encode(q),
                limit.min(25)
            );
            let body = get(client, &url).await?;
            let mut items = parse_modelscope(&body, kind)?;
            items.truncate(limit);
            Ok::<_, OmogError>(items)
        }
    };
    match tokio::join!(fetch("model"), fetch("dataset")) {
        (Ok(mut a), Ok(b)) => {
            a.extend(b);
            Ok(a)
        }
        (Ok(a), Err(_)) | (Err(_), Ok(a)) if !a.is_empty() => Ok(a),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepoFile {
    pub path: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// Returns files, number of raw entries on this page, and total entries if reported.
pub fn parse_files(body: &str) -> Result<(Vec<RepoFile>, usize, Option<u64>)> {
    let root = parse(body, "modelscope")?;
    if root.get("Success").and_then(Value::as_bool) == Some(false) {
        return Err(OmogError::Http("modelscope file listing failed".into()));
    }
    let files = root
        .pointer("/Data/Files")
        .and_then(Value::as_array)
        .ok_or_else(|| OmogError::Http("modelscope parse: missing file list".into()))?;
    let mut out = Vec::new();
    for f in files {
        match s(f, "Type") {
            Some("tree") => continue,
            Some("blob") => {}
            _ => return Err(OmogError::Http("modelscope file listing contains an unknown entry type".into())),
        }
        let path = f
            .get("Path")
            .and_then(Value::as_str)
            .filter(|p| safe_file(p))
            .ok_or_else(|| OmogError::UnsafePath { path: f.to_string().into(), reason: "unsafe ModelScope file path".into() })?;
        let sha256 = s(f, "Sha256")
            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase);
        out.push(RepoFile { path: path.into(), size: n(f, "Size"), sha256 });
    }
    Ok((out, files.len(), root.get("TotalCount").and_then(Value::as_u64)))
}

pub async fn list_files(client: &reqwest::Client, base: &str, kind: &str, repo: &str) -> Result<Vec<RepoFile>> {
    if !valid_repo(repo) {
        return Err(OmogError::InvalidArg(format!("invalid ModelScope repository '{repo}'")));
    }
    let path = encode_path(repo);
    if kind != "dataset" {
        let url = format!("{base}/api/v1/models/{path}/repo/files?Revision=master&Recursive=true");
        let (files, _, _) = parse_files(&get(client, &url).await?)?;
        return Ok(files);
    }
    let mut all = Vec::new();
    let mut seen = HashSet::new();
    let mut entries = 0u64;
    for page in 1..=1000 {
        let url = format!(
            "{base}/api/v1/datasets/{path}/repo/tree?Revision=master&Root=&Recursive=true&PageNumber={page}&PageSize=100"
        );
        let (files, raw, total) = parse_files(&get(client, &url).await?)?;
        entries += raw as u64;
        for f in files {
            if !seen.insert(f.path.clone()) {
                return Err(OmogError::Http("modelscope dataset listing repeated a file".into()));
            }
            all.push(f);
        }
        if total.is_some_and(|t| entries >= t) || (total.is_none() && raw < 100) {
            return Ok(all);
        }
        if raw == 0 {
            return Err(OmogError::Http("modelscope dataset listing ended before all files were returned".into()));
        }
    }
    Err(OmogError::Http("modelscope dataset has too many files to download as one repository".into()))
}

pub fn file_url(base: &str, kind: &str, repo: &str, path: &str) -> String {
    let section = if kind == "dataset" { "datasets" } else { "models" };
    format!("{base}/{section}/{}/resolve/master/{}", encode_path(repo), encode_path(path))
}

pub fn is_modelscope_variant(v: &crate::db::VariantRecord) -> bool {
    v.id.starts_with("ms-")
        && v.infohash_v1.is_none()
        && v.infohash_v2.is_none()
        && (v.magnet_uri.starts_with("https://modelscope.cn/models/")
            || v.magnet_uri.starts_with("https://modelscope.cn/datasets/"))
}

/// Fetches the default public ModelScope model and dataset listings for catalog sync.
pub async fn fetch_featured() -> Result<Vec<CatalogBundle>> {
    let client = client(Duration::from_secs(5))?;
    let mu = format!("{MODELSCOPE_BASE}/openapi/v1/models?page_number=1&page_size=15");
    let du = format!("{MODELSCOPE_BASE}/openapi/v1/datasets?page_number=1&page_size=15");
    let (m, d) = tokio::join!(get(&client, &mu), get(&client, &du));
    let m = m.and_then(|b| parse_modelscope(&b, "model"));
    let d = d.and_then(|b| parse_modelscope(&b, "dataset"));
    match (m, d) {
        (Ok(mut a), Ok(b)) => {
            a.extend(b);
            Ok(a)
        }
        (Ok(a), Err(_)) | (Err(_), Ok(a)) if !a.is_empty() => Ok(a),
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}
