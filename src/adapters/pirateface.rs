//! Pirate Face: public catalog search followed by batched torrent and card metadata.
//! Uses the API host documented by Pirate Face for programmatic torrent clients.
use crate::adapters::CatalogBundle;
use crate::adapters::hub_common::*;
use crate::error::{OmogError, Result};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

pub const PIRATEFACE_API: &str = "https://api.pirateface.co";
pub const PIRATEFACE_WEB: &str = "https://pirateface.co";
pub const PIRATEFACE_TRACKER: &str = "udp://tracker.pirateface.co:6969/announce";

fn hex_hash(h: &str, len: usize) -> Option<String> {
    (h.len() == len && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| h.to_ascii_lowercase())
}

fn base32_v1(h: &str) -> Option<String> {
    if h.len() != 32 {
        return None;
    }
    let mut bits = 0u32;
    let mut acc = 0u32;
    let mut out = Vec::new();
    for c in h.to_ascii_uppercase().bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        acc = (acc << 5) | u32::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (out.len() == 20).then(|| hex::encode(out))
}

fn torrent_url(t: &Value) -> Option<String> {
    let raw = s(t, "torrent").or_else(|| s(t, "torrent_url"))?;
    let full = if raw.starts_with('/') && !raw.starts_with("//") {
        format!("{PIRATEFACE_API}{raw}")
    } else {
        raw.to_string()
    };
    let u = reqwest::Url::parse(&full).ok()?;
    (u.scheme() == "https"
        && matches!(u.host_str(), Some("pirateface.co" | "api.pirateface.co"))
        && u.path().ends_with(".torrent"))
    .then_some(full)
}

#[derive(Debug, Default, PartialEq)]
pub struct Hashes {
    pub v1: Option<String>,
    pub v2: Option<String>,
}

/// Extracts and cross-checks v1/v2 hashes. Conflicting or malformed identifiers are rejected.
pub fn extract_hashes(t: &Value) -> Option<Hashes> {
    let mut h = Hashes::default();
    let mut bad = false;
    let mut set = |slot: &mut Option<String>, value: Option<String>| match value {
        Some(v) => {
            if slot.as_ref().is_some_and(|old| old != &v) {
                bad = true;
            }
            *slot = Some(v);
        }
        None => bad = true,
    };
    if let Some(magnet) = s(t, "magnet") {
        let u = reqwest::Url::parse(magnet).ok()?;
        if u.scheme() != "magnet" {
            return None;
        }
        for (k, v) in u.query_pairs() {
            if k != "xt" {
                continue;
            }
            let lower = v.to_ascii_lowercase();
            if lower.starts_with("urn:btih:") {
                let raw = &v[9..];
                set(&mut h.v1, hex_hash(raw, 40).or_else(|| base32_v1(raw)));
            } else if let Some(raw) = lower.strip_prefix("urn:btmh:") {
                set(&mut h.v2, raw.strip_prefix("1220").and_then(|x| hex_hash(x, 64)));
            }
        }
    }
    if let Some(raw) = s(t, "infohash").or_else(|| s(t, "infohash_v1")) {
        if raw.len() == 64 {
            set(&mut h.v2, hex_hash(raw, 64));
        } else {
            set(&mut h.v1, hex_hash(raw, 40));
        }
    }
    if let Some(raw) = s(t, "infohash_v2") {
        let lower = raw.to_ascii_lowercase();
        let v = if lower.len() == 68 { lower.strip_prefix("1220").unwrap_or(&lower) } else { &lower };
        set(&mut h.v2, hex_hash(v, 64));
    }
    if h.v1.is_none()
        && h.v2.is_none()
        && let Some(url) = torrent_url(t)
    {
        let u = reqwest::Url::parse(&url).ok()?;
        let file = u.path().rsplit('/').next()?.strip_suffix(".torrent")?;
        if file.len() == 64 {
            set(&mut h.v2, hex_hash(file, 64));
        } else {
            set(&mut h.v1, hex_hash(file, 40));
        }
    }
    (!bad && (h.v1.is_some() || h.v2.is_some())).then_some(h)
}

fn category(c: &Value, t: &Value, repo: &str) -> &'static str {
    if repo.starts_with("datasets/") {
        return "dataset";
    }
    for obj in [c, t] {
        for key in ["repoType", "repo_type", "itemType", "item_type", "type"] {
            match s(obj, key).map(str::to_ascii_lowercase).as_deref() {
                Some("dataset" | "datasets") => return "dataset",
                Some("tool" | "tools") => return "tool",
                _ => {}
            }
        }
    }
    "model"
}

fn split_repo(raw: &str) -> Option<(String, bool)> {
    let (repo, ds) = match raw.strip_prefix("datasets/") {
        Some(r) => (r, true),
        None => (raw, false),
    };
    valid_repo(repo).then(|| (repo.to_string(), ds))
}

pub fn parse_search(body: &str) -> Result<Vec<Value>> {
    match parse(body, "pirateface")? {
        Value::Array(a) => Ok(a),
        _ => Err(OmogError::Http("pirateface parse: expected catalog array".into())),
    }
}

pub fn parse_bundles(catalog: &[Value], torrents: &str, cards: Option<&str>) -> Result<Vec<CatalogBundle>> {
    let root = parse(torrents, "pirateface")?;
    let mut by_repo: HashMap<String, Value> = HashMap::new();
    let list = root.get("torrents").unwrap_or(&root);
    match list {
        Value::Object(map) => {
            for (k, v) in map {
                if v.is_object() {
                    by_repo.insert(k.to_lowercase(), v.clone());
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(r) = s(v, "repoId") {
                    by_repo.insert(r.to_lowercase(), v.clone());
                }
            }
        }
        _ => return Err(OmogError::Http("pirateface parse: missing torrents".into())),
    }
    let mut card_map: HashMap<String, Value> = HashMap::new();
    if let Some(cards) = cards
        && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(cards)
    {
        for c in arr {
            if let Some(id) = s(&c, "id") {
                card_map.insert(id.to_lowercase(), c.clone());
            }
        }
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for c in catalog {
        let Some(raw_repo) = s(c, "repoId") else { continue };
        let Some((repo, is_ds)) = split_repo(raw_repo) else { continue };
        let key = raw_repo.to_lowercase();
        let Some(t) = by_repo.get(&key) else { continue };
        let card = card_map.get(&key).unwrap_or(&Value::Null);
        if [c, t, card].iter().any(|v| truthy(v, "accessDisabled")) {
            continue;
        }
        if s(t, "status").is_some_and(|st| st != "approved") {
            continue;
        }
        let Some(hashes) = extract_hashes(t) else { continue };
        let hash = hashes.v1.as_deref().or(hashes.v2.as_deref()).unwrap_or_default().to_string();
        if !seen.insert(hash.clone()) {
            continue;
        }
        let kind = if is_ds { "dataset" } else { category(c, t, raw_repo) };
        let mut magnet = s(t, "magnet").map(str::to_string).unwrap_or_else(|| {
            let mut m = if let Some(v1) = &hashes.v1 {
                format!("magnet:?xt=urn:btih:{v1}")
            } else {
                format!("magnet:?xt=urn:btmh:1220{}", hashes.v2.as_deref().unwrap_or_default())
            };
            if hashes.v1.is_some()
                && let Some(v2) = &hashes.v2
            {
                m.push_str(&format!("&xt=urn:btmh:1220{v2}"));
            }
            m.push_str(&format!("&dn={}", encode(&repo)));
            m
        });
        let tracker = encode(PIRATEFACE_TRACKER);
        let has_tracker = reqwest::Url::parse(&magnet)
            .map(|u| u.query_pairs().any(|(k, v)| k == "tr" && v == PIRATEFACE_TRACKER))
            .unwrap_or(false);
        if !has_tracker {
            magnet.push_str(&format!("&tr={tracker}"));
        }
        let mut webseeds = Vec::new();
        if let Ok(u) = reqwest::Url::parse(&magnet) {
            for (k, v) in u.query_pairs() {
                if k == "ws" && (v.starts_with("https://") || v.starts_with("http://")) {
                    webseeds.push(v.into_owned());
                }
            }
        }
        let files: Vec<String> = t
            .get("files")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|f| f.as_str().or_else(|| s(f, "path")))
                    .filter(|p| safe_file(p))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let pickle = files.iter().any(|f| is_pickle(f));
        let size = [n(t, "sizeBytes"), n(c, "sizeBytes"), n(card, "sizeBytes"), n(c, "repoBytes"), n(card, "repoBytes")]
            .into_iter()
            .find(|x| *x > 0)
            .unwrap_or(0);
        let mut formats: Vec<String> = Vec::new();
        if let Some(f) = s(c, "format").or_else(|| s(card, "format")) {
            formats.push(f.to_ascii_lowercase());
        }
        for f in &files {
            let lower = f.to_ascii_lowercase();
            for (ext, fmt) in [(".gguf", "gguf"), (".safetensors", "safetensors"), (".parquet", "parquet"), (".onnx", "onnx")] {
                if lower.ends_with(ext) && !formats.iter().any(|x| x == fmt) {
                    formats.push(fmt.into());
                }
            }
        }
        let license = s(c, "license").or_else(|| s(card, "license")).unwrap_or("UNKNOWN").to_string();
        let seeds = if t.get("seeders").is_some_and(|v| !v.is_null()) {
            count(t, "seeders")
        } else {
            count(card, "seed")
        };
        let leechers = if t.get("leechers").is_some_and(|v| !v.is_null()) {
            count(t, "leechers")
        } else {
            count(card, "leech")
        };
        let cat = match kind {
            "dataset" => "dataset".to_string(),
            "tool" => "tool".to_string(),
            _ => match s(c, "type").or_else(|| s(card, "type")) {
                Some("vis") => "vision".into(),
                Some(x) if x != "model" => x.to_string(),
                _ => "llm".into(),
            },
        };
        let mut tags = Vec::new();
        if let Some(task) = s(c, "task").or_else(|| s(card, "task")) {
            tags.push(task.to_string());
        }
        let page = format!("{PIRATEFACE_WEB}/{}", encode_path(raw_repo));
        let mut bundle = build(Meta {
            hub: "pirateface",
            repo: &repo,
            kind,
            category: cat,
            revision: s(t, "revision").or_else(|| s(c, "revision")).unwrap_or("main").into(),
            summary: format!("Pirate Face {kind} torrent"),
            license,
            formats,
            tags,
            released: s(c, "observedAt").unwrap_or("").into(),
            likes: count(c, "likes").max(count(card, "likes")),
            size,
            seeds,
            leechers,
            files,
            pickle,
            gated: truthy(t, "gated") || truthy(c, "gated"),
            variant_id: format!("pf-{hash}"),
            v1: hashes.v1,
            v2: hashes.v2,
            download: magnet,
            webseeds,
            trust: json!({
                "source": "pirateface",
                "page_url": page,
                "torrent_url": torrent_url(t),
            }),
        });
        bundle.variants[0].packing_version = s(t, "servedSpec").map(|v| format!("mps-{}", v.trim_start_matches('v')));
        out.push(bundle);
    }
    Ok(out)
}

pub async fn search_pirateface(query: &str, item_type: Option<&str>, limit: usize) -> Result<Vec<CatalogBundle>> {
    search_at(PIRATEFACE_API, query, item_type, limit, REQUEST_TIMEOUT).await
}

pub async fn search_at(
    base: &str,
    query: &str,
    item_type: Option<&str>,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<CatalogBundle>> {
    let q: String = query.trim().chars().take(200).collect();
    if q.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let client = client(timeout)?;
    let body = get(&client, &format!("{base}/api/catalog/search?q={}&page=1", encode(&q.to_lowercase()))).await?;
    let filter = kind_filter(item_type);
    let mut seen = HashSet::new();
    let catalog: Vec<Value> = parse_search(&body)?
        .into_iter()
        .filter(|c| {
            s(c, "repoId").is_some_and(|r| {
                split_repo(r).is_some()
                    && !truthy(c, "accessDisabled")
                    && filter.is_none_or(|f| category(c, &Value::Null, r) == f)
                    && seen.insert(r.to_lowercase())
            })
        })
        .take(limit.min(30))
        .collect();
    if catalog.is_empty() {
        return Ok(Vec::new());
    }
    let ids = catalog
        .iter()
        .filter_map(|c| s(c, "repoId"))
        .map(encode)
        .collect::<Vec<_>>()
        .join(",");
    let torrent_url = format!("{base}/api/torrents?repos={ids}");
    let cards_url = format!("{base}/api/models/cards?ids={ids}");
    let (torrents, cards) = tokio::join!(get(&client, &torrent_url), async {
        tokio::time::timeout(timeout.min(Duration::from_secs(3)), get(&client, &cards_url)).await
    });
    let cards = cards.ok().and_then(Result::ok);
    let mut out = parse_bundles(&catalog, &torrents?, cards.as_deref())?;
    out.retain(|b| filter.is_none_or(|f| b.item.item_type == f));
    Ok(out)
}

/// Fetches Pirate Face's featured home catalog for an explicit catalog sync.
pub async fn fetch_featured() -> Result<Vec<CatalogBundle>> {
    let client = client(REQUEST_TIMEOUT)?;
    let home = parse(&get(&client, &format!("{PIRATEFACE_API}/api/home")).await?, "pirateface")?;
    let mut catalog: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    let makers = home.get("makers").and_then(Value::as_array).cloned().unwrap_or_default();
    let spotlights = home.get("spotlights").and_then(Value::as_array).cloned().unwrap_or_default();
    for mut c in makers.into_iter().chain(spotlights) {
        let Some(repo) = s(&c, "repoId").or_else(|| s(&c, "id")).map(str::to_string) else { continue };
        if split_repo(&repo).is_some() && seen.insert(repo.to_lowercase()) {
            c["repoId"] = Value::String(repo);
            catalog.push(c);
        }
    }
    if catalog.is_empty() {
        return Ok(Vec::new());
    }
    let ids = catalog.iter().filter_map(|c| s(c, "repoId")).map(encode).collect::<Vec<_>>().join(",");
    let torrents = get(&client, &format!("{PIRATEFACE_API}/api/torrents?repos={ids}")).await?;
    parse_bundles(&catalog, &torrents, None)
}
