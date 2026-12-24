
//! Omog v2 News subsystem: feed configuration, RSS / Atom / JSON Feed parsing,
//! ETag-cached polling, and policy-feed opt-in enforcement.
//!
//! HARD RULE: when news_policy_enabled == false the poller makes ZERO network calls
//! to policy feeds (they are filtered out before any request is built), and the
//! read APIs exclude policy items.

use crate::db::{Database, NewsItem};
use crate::error::{OmogError, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const NEWS_KINDS: &[&str] = &["models", "tools", "datasets", "policy"];
pub const DEFAULT_NEWS_KINDS: &[&str] = &["models", "tools", "datasets"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NewsKind {
    Models,
    Tools,
    Datasets,
    Policy,
}

impl NewsKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            NewsKind::Models => "models",
            NewsKind::Tools => "tools",
            NewsKind::Datasets => "datasets",
            NewsKind::Policy => "policy",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "models" | "model" => Some(NewsKind::Models),
            "tools" | "tool" => Some(NewsKind::Tools),
            "datasets" | "dataset" => Some(NewsKind::Datasets),
            "policy" => Some(NewsKind::Policy),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeedFormat {
    Rss,
    Atom,
    Json,
    /// Detect from the response body.
    Auto,
}

/// Mimir's live-verified Dec 25 beta starter feed pack (32 feeds + the OIF AI Legislation Tracker flagship Policy source:
/// models 12, tools 8, datasets 5, policy_access 8). Embedded verbatim.
pub const STARTER_NEWS_FEEDS_JSON: &str = include_str!("../data/news-feeds-starter.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum KeywordFilterMode {
    #[default]
    Include,
    Exclude,
}

/// One configured news feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewsFeedConfig {
    pub id: String,
    pub name: String,
    pub url: String,
    pub kind: NewsKind,
    #[serde(default = "auto_format")]
    pub format: FeedFormat,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_poll_minutes")]
    pub poll_interval_minutes: u64,
    /// Send If-None-Match when a stored ETag exists (false when the server's ETag is unstable,
    /// e.g. oMLX releases, or conditional requests are ignored, e.g. CSET).
    #[serde(default = "default_true")]
    pub supports_etag: bool,
    /// Send If-Modified-Since when a stored Last-Modified exists.
    #[serde(default = "default_true")]
    pub supports_last_modified: bool,
    #[serde(default)]
    pub keyword_filters: Vec<String>,
    #[serde(default)]
    pub keyword_filter_mode: KeywordFilterMode,
}

fn auto_format() -> FeedFormat {
    FeedFormat::Auto
}
fn default_true() -> bool {
    true
}
fn default_poll_minutes() -> u64 {
    60
}

impl NewsFeedConfig {
    pub fn new(id: &str, name: &str, url: &str, kind: NewsKind) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            url: url.into(),
            kind,
            format: FeedFormat::Auto,
            enabled: true,
            poll_interval_minutes: 60,
            supports_etag: true,
            supports_last_modified: true,
            keyword_filters: Vec::new(),
            keyword_filter_mode: KeywordFilterMode::Include,
        }
    }

    /// Case-insensitive keyword filter over title + summary.
    pub fn passes_filter(&self, title: &str, summary: &str) -> bool {
        if self.keyword_filters.is_empty() {
            return true;
        }
        let hay = format!("{title} {summary}").to_lowercase();
        let hit = self.keyword_filters.iter().any(|k| {
            let k = k.to_lowercase();
            if k.chars().all(|c| c.is_ascii_alphanumeric()) && k.len() <= 4 {
                // Short tokens such as "AI", "BIS", "GPU" match whole words only.
                hay.split(|c: char| !c.is_alphanumeric()).any(|w| w == k)
            } else {
                hay.contains(&k)
            }
        });
        match self.keyword_filter_mode {
            KeywordFilterMode::Include => hit,
            KeywordFilterMode::Exclude => !hit,
        }
    }
}

#[derive(Deserialize)]
struct StarterPackFile {
    feeds: Vec<StarterPackFeed>,
}

#[derive(Deserialize)]
struct StarterPackFeed {
    id: String,
    name: String,
    category: String,
    #[serde(default = "default_true")]
    default_enabled: bool,
    url: String,
    #[serde(default)]
    format: Option<String>,
    #[serde(default = "default_poll_minutes")]
    poll_interval_minutes: u64,
    #[serde(default)]
    supports_etag: bool,
    #[serde(default)]
    conditional_get: Option<StarterConditional>,
    #[serde(default)]
    keyword_filters: Vec<String>,
    #[serde(default)]
    keyword_filter_mode: Option<String>,
}

#[derive(Deserialize)]
struct StarterConditional {
    #[serde(default)]
    supports_if_modified_since: bool,
    #[serde(default)]
    last_modified_header_present: bool,
    #[serde(default)]
    conditional_status: Option<u16>,
}

/// Starter feed list parsed from Mimir's embedded omog_news_feeds_v2 pack.
/// Policy keyword filters are recorded in the pack as "recommended, user-adjustable" and are
/// NOT applied by default (they would silently drop policy stories); category filters for
/// NostrFace / OpenFace listings ARE applied.
pub fn starter_feeds() -> Vec<NewsFeedConfig> {
    let pack: StarterPackFile = match serde_json::from_str(STARTER_NEWS_FEEDS_JSON) {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    pack.feeds
        .into_iter()
        .filter_map(|f| {
            let kind = match f.category.as_str() {
                "policy_access" | "policy" => NewsKind::Policy,
                other => NewsKind::parse(other)?,
            };
            let format = match f.format.as_deref() {
                Some("rss") => FeedFormat::Rss,
                Some("atom") => FeedFormat::Atom,
                Some("json") => FeedFormat::Json,
                _ => FeedFormat::Auto,
            };
            let cond = f.conditional_get.as_ref();
            let supports_last_modified = cond
                .map(|c| c.supports_if_modified_since || (c.last_modified_header_present && c.conditional_status == Some(304)))
                .unwrap_or(false);
            let apply_keywords = kind != NewsKind::Policy;
            Some(NewsFeedConfig {
                id: f.id,
                name: f.name,
                url: f.url,
                kind,
                format,
                enabled: f.default_enabled,
                poll_interval_minutes: f.poll_interval_minutes,
                supports_etag: f.supports_etag,
                supports_last_modified,
                keyword_filters: if apply_keywords { f.keyword_filters } else { Vec::new() },
                keyword_filter_mode: match f.keyword_filter_mode.as_deref() {
                    Some(m) if m.starts_with("exclude") => KeywordFilterMode::Exclude,
                    _ => KeywordFilterMode::Include,
                },
            })
        })
        .collect()
}

/// Resolved feed entry combining built-in starter feeds, per-feed overrides, and user custom feeds.
#[derive(Debug, Clone)]
pub struct ResolvedNewsFeed {
    pub config: NewsFeedConfig,
    pub builtin: bool,
    /// User's per-feed enabled toggle (independent of global news_policy_enabled gate).
    pub user_enabled: bool,
    /// Effective active state used by the poller (policy feeds require BOTH user_enabled AND policy_enabled).
    pub active: bool,
}

/// Resolves all configured feeds (starter + custom) against OmogConfig overrides.
pub fn resolve_feeds_for_config(cfg: &crate::config::OmogConfig) -> Vec<ResolvedNewsFeed> {
    let mut out: Vec<ResolvedNewsFeed> = Vec::new();
    for mut f in starter_feeds() {
        let base_user_enabled = if f.kind == NewsKind::Policy { true } else { f.enabled };
        let user_enabled = cfg
            .news_feed_overrides
            .get(&f.id)
            .copied()
            .unwrap_or(base_user_enabled);
        let active = user_enabled && (f.kind != NewsKind::Policy || cfg.news_policy_enabled);
        f.enabled = active;
        out.push(ResolvedNewsFeed {
            config: f,
            builtin: true,
            user_enabled,
            active,
        });
    }
    for c in &cfg.custom_news_feeds {
        let Some(kind) = NewsKind::parse(&c.kind) else { continue };
        let format = match c.format.trim().to_ascii_lowercase().as_str() {
            "rss" => FeedFormat::Rss,
            "atom" => FeedFormat::Atom,
            "json" => FeedFormat::Json,
            _ => FeedFormat::Auto,
        };
        let active = c.enabled && (kind != NewsKind::Policy || cfg.news_policy_enabled);
        let mut fc = NewsFeedConfig::new(&c.id, &c.name, &c.url, kind);
        fc.format = format;
        fc.enabled = active;
        fc.poll_interval_minutes = c.poll_interval_minutes.max(5);
        out.push(ResolvedNewsFeed {
            config: fc,
            builtin: false,
            user_enabled: c.enabled,
            active,
        });
    }
    out
}

/// Returns only the feeds that are enabled and permitted by cfg (skipping disabled feeds and
/// skipping all policy feeds when cfg.news_policy_enabled == false).
pub fn feeds_to_poll_for_config(cfg: &crate::config::OmogConfig) -> Vec<NewsFeedConfig> {
    resolve_feeds_for_config(cfg)
        .into_iter()
        .filter(|r| r.active)
        .map(|r| r.config)
        .collect()
}

/// Returns the feeds the poller is allowed to contact. Policy feeds are removed
/// entirely when the policy opt-in is off, so no request is ever made to them.
pub fn feeds_to_poll(feeds: &[NewsFeedConfig], policy_enabled: bool) -> Vec<NewsFeedConfig> {
    feeds
        .iter()
        // Policy feeds ship with default_enabled=false (opt-in category); the global
        // news_policy_enabled switch is what turns them on.
        .filter(|f| f.enabled || f.kind == NewsKind::Policy)
        .filter(|f| policy_enabled || f.kind != NewsKind::Policy)
        .cloned()
        .collect()
}

/// Parses the kinds query (comma list). None => the default three (models, tools, datasets).
/// Policy is only kept when policy_enabled is true.
pub fn resolve_kinds(kinds: Option<&str>, policy_enabled: bool) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    match kinds {
        None => out.extend(DEFAULT_NEWS_KINDS.iter().map(|s| s.to_string())),
        Some(raw) if raw.trim().is_empty() || raw.trim().eq_ignore_ascii_case("all") => {
            out.extend(DEFAULT_NEWS_KINDS.iter().map(|s| s.to_string()));
            if policy_enabled {
                out.push("policy".into());
            }
        }
        Some(raw) => {
            for part in raw.split(',') {
                if part.trim().is_empty() {
                    continue;
                }
                let k = NewsKind::parse(part).ok_or_else(|| {
                    OmogError::InvalidArg(format!(
                        "unknown news kind '{}'; expected models, tools, datasets, policy",
                        part.trim()
                    ))
                })?;
                let s = k.as_str().to_string();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    if !policy_enabled {
        out.retain(|k| k != "policy");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Fetching (trait so tests can use an offline mock and count requests)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct FetchRequest {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone)]
pub enum FetchResponse {
    NotModified,
    Body {
        body: String,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

#[async_trait]
pub trait FeedFetcher: Send + Sync {
    async fn fetch(&self, req: &FetchRequest) -> Result<FetchResponse>;
}

/// Real HTTP fetcher with conditional requests (If-None-Match / If-Modified-Since).
pub struct HttpFeedFetcher {
    client: reqwest::Client,
}

impl HttpFeedFetcher {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("omog/", env!("CARGO_PKG_VERSION"), " news"))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self { client }
    }
}

impl Default for HttpFeedFetcher {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl FeedFetcher for HttpFeedFetcher {
    async fn fetch(&self, req: &FetchRequest) -> Result<FetchResponse> {
        let mut rb = self.client.get(&req.url);
        if let Some(e) = &req.etag {
            rb = rb.header(reqwest::header::IF_NONE_MATCH, e);
        }
        if let Some(lm) = &req.last_modified {
            rb = rb.header(reqwest::header::IF_MODIFIED_SINCE, lm);
        }
        let resp = rb
            .send()
            .await
            .map_err(|e| OmogError::InvalidArg(format!("feed fetch failed for {}: {e}", req.url)))?;
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(FetchResponse::NotModified);
        }
        if !resp.status().is_success() {
            return Err(OmogError::InvalidArg(format!(
                "feed {} returned HTTP {}",
                req.url,
                resp.status()
            )));
        }
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let last_modified = resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = resp
            .text()
            .await
            .map_err(|e| OmogError::InvalidArg(format!("feed body read failed for {}: {e}", req.url)))?;
        Ok(FetchResponse::Body { body, etag, last_modified })
    }
}

/// Offline fetcher for tests: serves canned bodies and records every requested URL.
#[derive(Default)]
pub struct MockFeedFetcher {
    pub bodies: Mutex<HashMap<String, String>>,
    pub requests: Mutex<Vec<FetchRequest>>,
    pub not_modified_urls: Mutex<Vec<String>>,
}

impl MockFeedFetcher {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&self, url: &str, body: &str) {
        self.bodies.lock().unwrap().insert(url.to_string(), body.to_string());
    }
    pub fn requested_urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().iter().map(|r| r.url.clone()).collect()
    }
}

#[async_trait]
impl FeedFetcher for MockFeedFetcher {
    async fn fetch(&self, req: &FetchRequest) -> Result<FetchResponse> {
        self.requests.lock().unwrap().push(req.clone());
        if self.not_modified_urls.lock().unwrap().contains(&req.url) {
            return Ok(FetchResponse::NotModified);
        }
        match self.bodies.lock().unwrap().get(&req.url) {
            Some(b) => Ok(FetchResponse::Body {
                body: b.clone(),
                etag: Some(format!("\"{}\"", b.len())),
                last_modified: None,
            }),
            None => Err(OmogError::InvalidArg(format!("mock: no body for {}", req.url))),
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedEntry {
    pub title: String,
    pub url: String,
    pub summary: String,
    pub published: Option<DateTime<Utc>>,
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let mut window = tail.len().min(12);
        while !tail.is_char_boundary(window) {
            window -= 1;
        }
        if let Some(end) = tail[..window].find(';') {
            let ent = &tail[1..end];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ => ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse::<u32>().ok()))
                    .and_then(char::from_u32),
            };
            if let Some(c) = decoded {
                out.push(c);
                rest = &tail[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

fn strip_html(s: &str) -> String {
    let decoded = decode_entities(s);
    let s = decoded.as_str();
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push('…');
    t
}

/// Extracts the inner text of the first <tag ...>...</tag> in xml (handles namespaces and CDATA).
fn tag_text(xml: &str, tag: &str) -> Option<String> {
    let bytes = xml;
    let mut search_from = 0;
    while let Some(rel) = bytes[search_from..].find('<') {
        let start = search_from + rel;
        let after = &bytes[start + 1..];
        let name_end = after
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(after.len());
        let raw_name = &after[..name_end];
        let local = raw_name.rsplit(':').next().unwrap_or(raw_name);
        if local == tag && !after.starts_with('/') {
            let open_end = bytes[start..].find('>')? + start;
            if bytes[..open_end].ends_with('/') {
                return Some(String::new());
            }
            let close_pat = format!("</{raw_name}>");
            let inner_start = open_end + 1;
            let close = bytes[inner_start..].find(&close_pat)? + inner_start;
            let inner = bytes[inner_start..close].trim();
            let inner = inner
                .strip_prefix("<![CDATA[")
                .and_then(|s| s.strip_suffix("]]>"))
                .unwrap_or(inner);
            return Some(inner.trim().to_string());
        }
        search_from = start + 1;
    }
    None
}

/// Extracts blocks delimited by <tag ...> ... </tag>.
fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut from = 0;
    while let Some(rel) = xml[from..].find(&open) {
        let start = from + rel;
        let next = xml[start + open.len()..].chars().next();
        if !matches!(next, Some(c) if c.is_whitespace() || c == '>') {
            from = start + open.len();
            continue;
        }
        let Some(crel) = xml[start..].find(&close) else { break };
        let end = start + crel + close.len();
        out.push(&xml[start..end]);
        from = end;
    }
    out
}

/// Atom <link href="..."/>: prefers rel="alternate", else the first link with href.
fn atom_link(entry: &str) -> Option<String> {
    let mut first: Option<String> = None;
    let mut from = 0;
    while let Some(rel) = entry[from..].find("<link") {
        let start = from + rel;
        let end = entry[start..].find('>')? + start;
        let tag = &entry[start..end];
        let href = attr(tag, "href");
        let relv = attr(tag, "rel");
        if let Some(h) = href {
            if relv.as_deref().is_none_or(|r| r == "alternate") {
                return Some(decode_entities(&h));
            }
            if first.is_none() {
                first = Some(decode_entities(&h));
            }
        }
        from = end + 1;
    }
    first
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(rel) = tag[from..].find(name) {
        let start = from + rel;
        let before_ok = start == 0 || tag[..start].chars().last().is_some_and(|c| c.is_whitespace());
        let rest = &tag[start + name.len()..];
        let rest_trim = rest.trim_start();
        if before_ok && rest_trim.starts_with('=') {
            let v = rest_trim[1..].trim_start();
            let q = v.chars().next()?;
            if q == '"' || q == '\'' {
                let end = v[1..].find(q)? + 1;
                return Some(v[1..end].to_string());
            }
        }
        from = start + name.len();
    }
    None
}

pub fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&Utc));
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(s) {
        return Some(d.with_timezone(&Utc));
    }
    // Common non-standard variants, e.g. "2026-12-20 10:00:00" or date only.
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d"] {
        if let Ok(n) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return Some(n.and_utc());
        }
        if fmt == "%Y-%m-%d"
            && let Ok(d) = chrono::NaiveDate::parse_from_str(s, fmt)
        {
            return d.and_hms_opt(0, 0, 0).map(|n| n.and_utc());
        }
    }
    None
}

pub fn parse_feed(body: &str) -> Vec<ParsedEntry> {
    let trimmed = body.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('{') {
        return parse_json_feed(trimmed);
    }
    if trimmed.contains("<entry") {
        return parse_atom(trimmed);
    }
    parse_rss(trimmed)
}

fn parse_rss(xml: &str) -> Vec<ParsedEntry> {
    blocks(xml, "item")
        .into_iter()
        .filter_map(|item| {
            let title = strip_html(&tag_text(item, "title").unwrap_or_default());
            let link = tag_text(item, "link").map(|s| decode_entities(&s)).unwrap_or_default();
            let url = if link.is_empty() {
                tag_text(item, "guid").map(|s| decode_entities(&s)).unwrap_or_default()
            } else {
                link
            };
            if title.is_empty() && url.is_empty() {
                return None;
            }
            let summary = tag_text(item, "description")
                .or_else(|| tag_text(item, "encoded"))
                .map(|s| truncate_chars(&strip_html(&s), 400))
                .unwrap_or_default();
            let published = tag_text(item, "pubDate")
                .or_else(|| tag_text(item, "date"))
                .or_else(|| tag_text(item, "published"))
                .and_then(|s| parse_date(&decode_entities(&s)));
            Some(ParsedEntry { title, url, summary, published })
        })
        .collect()
}

fn parse_atom(xml: &str) -> Vec<ParsedEntry> {
    blocks(xml, "entry")
        .into_iter()
        .filter_map(|entry| {
            let title = strip_html(&tag_text(entry, "title").unwrap_or_default());
            let url = atom_link(entry)
                .or_else(|| tag_text(entry, "id").map(|s| decode_entities(&s)))
                .unwrap_or_default();
            if title.is_empty() && url.is_empty() {
                return None;
            }
            let summary = tag_text(entry, "summary")
                .or_else(|| tag_text(entry, "content"))
                .map(|s| truncate_chars(&strip_html(&s), 400))
                .unwrap_or_default();
            let published = tag_text(entry, "published")
                .or_else(|| tag_text(entry, "updated"))
                .and_then(|s| parse_date(&decode_entities(&s)));
            Some(ParsedEntry { title, url, summary, published })
        })
        .collect()
}

fn parse_json_feed(body: &str) -> Vec<ParsedEntry> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let items = v
        .get("items")
        .or_else(|| v.get("entries"))
        .and_then(|i| i.as_array())
        .cloned()
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|it| {
            let title = it.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let raw_url = it
                .get("url")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim();
            let openface_hf = it.get("_openface").and_then(|of| {
                let repo_id = of.get("repo_id").and_then(|r| r.as_str())?.trim();
                if repo_id.is_empty() { return None; }
                let rtype = of.get("repo_type").and_then(|t| t.as_str()).unwrap_or("model");
                if rtype.eq_ignore_ascii_case("dataset") {
                    Some(format!("https://huggingface.co/datasets/{repo_id}"))
                } else {
                    Some(format!("https://huggingface.co/{repo_id}"))
                }
            });
            let url = if !raw_url.is_empty() && !raw_url.starts_with("magnet:") && !raw_url.contains("/api/v1/repos/") {
                raw_url.to_string()
            } else if let Some(hf) = openface_hf {
                hf
            } else {
                it.get("external_url")
                    .or_else(|| it.get("id"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            if title.is_empty() && url.is_empty() {
                return None;
            }
            let summary = it
                .get("summary")
                .or_else(|| it.get("content_text"))
                .and_then(|x| x.as_str())
                .map(|s| truncate_chars(&strip_html(s), 400))
                .unwrap_or_default();
            let published = it
                .get("date_published")
                .or_else(|| it.get("date_modified"))
                .and_then(|x| x.as_str())
                .and_then(parse_date);
            Some(ParsedEntry { title: strip_html(&title), url, summary, published })
        })
        .collect()
}

fn looks_breaking(title: &str) -> bool {
    let t = title.to_ascii_lowercase();
    t.starts_with("breaking") || t.contains("[breaking]") || t.contains("breaking:")
}

fn stable_id(kind: &str, url: &str, title: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update(b"|");
    h.update(if url.is_empty() { title.as_bytes() } else { url.as_bytes() });
    let d = h.finalize();
    format!("news-{}", hex::encode(&d[..8]))
}


// ---------------------------------------------------------------------------
// OIF AI Legislation Tracker (flagship opt-in Policy source)
// ---------------------------------------------------------------------------
//
// https://legislationtracker.ai/ is operated by the Open Intelligence Foundation.
// Its pages are drawn in the browser, so the records live in four public JSON files
// (each a top-level array, dates are ISO "YYYY-MM-DD"):
//   data/bills.json   federal bills   id "key",  activity "latest"[0], fallback "intro"
//   data/states.json  state measures  id "id",   activity "last", fallback "intro", then "year"
//   data/intl.json    CN / EU / UK    id "id" + "jur", activity "lastEvent", fallback "start"
//   data/legal.json   US litigation   id "id",   activity "lastEvent", fallback "filed"
// The data guide (llms-full.txt, "Linking to a record") gives the human-readable pages:
//   /federal?bill=<key>   /states?bill=<id>   /legal?case=<id>   /intl?j=<cn|eu|uk>&id=<id>
// Every stored item links to one of those pages, never to a /data/*.json file.

pub const OIF_FEED_ID: &str = "oif-ai-legislation-tracker";
pub const OIF_SOURCE_NAME: &str = "OIF AI Legislation Tracker";
pub const OIF_SITE: &str = "https://legislationtracker.ai";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OifDataset {
    Federal,
    States,
    Intl,
    Legal,
}

impl OifDataset {
    pub const ALL: [OifDataset; 4] = [OifDataset::Federal, OifDataset::States, OifDataset::Intl, OifDataset::Legal];

    pub fn data_url(&self) -> String {
        let file = match self {
            OifDataset::Federal => "bills",
            OifDataset::States => "states",
            OifDataset::Intl => "intl",
            OifDataset::Legal => "legal",
        };
        format!("{OIF_SITE}/data/{file}.json")
    }
}

/// One OIF record turned into a news story, keeping its activity date for sorting.
#[derive(Debug, Clone, PartialEq)]
pub struct OifEntry {
    pub entry: ParsedEntry,
    /// Latest legislative/legal activity (UTC midnight of the ISO date). None when undated.
    pub activity: Option<DateTime<Utc>>,
}

fn oif_str<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty())
}

fn oif_iso_date(s: &str) -> Option<DateTime<Utc>> {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|n| n.and_utc())
}

fn oif_date_field(v: &serde_json::Value, key: &str) -> Option<DateTime<Utc>> {
    oif_str(v, key).and_then(oif_iso_date)
}

/// Percent-encodes a record id for use in a query string (ids are normally plain ASCII).
fn oif_encode(id: &str) -> String {
    let mut out = String::new();
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn oif_state_name(code: &str) -> String {
    let name = match code.trim().to_ascii_uppercase().as_str() {
        "AK" => "Alaska", "AL" => "Alabama", "AR" => "Arkansas", "AZ" => "Arizona",
        "CA" => "California", "CO" => "Colorado", "CT" => "Connecticut", "DC" => "Washington, D.C.",
        "DE" => "Delaware", "FL" => "Florida", "GA" => "Georgia", "GU" => "Guam",
        "HI" => "Hawaii", "IA" => "Iowa", "ID" => "Idaho", "IL" => "Illinois",
        "IN" => "Indiana", "KS" => "Kansas", "KY" => "Kentucky", "LA" => "Louisiana",
        "MA" => "Massachusetts", "MD" => "Maryland", "ME" => "Maine", "MI" => "Michigan",
        "MN" => "Minnesota", "MO" => "Missouri", "MS" => "Mississippi", "MT" => "Montana",
        "NC" => "North Carolina", "ND" => "North Dakota", "NE" => "Nebraska", "NH" => "New Hampshire",
        "NJ" => "New Jersey", "NM" => "New Mexico", "NV" => "Nevada", "NY" => "New York",
        "OH" => "Ohio", "OK" => "Oklahoma", "OR" => "Oregon", "PA" => "Pennsylvania",
        "PR" => "Puerto Rico", "RI" => "Rhode Island", "SC" => "South Carolina", "SD" => "South Dakota",
        "TN" => "Tennessee", "TX" => "Texas", "UT" => "Utah", "VA" => "Virginia",
        "VI" => "U.S. Virgin Islands", "VT" => "Vermont", "WA" => "Washington", "WI" => "Wisconsin",
        "WV" => "West Virginia", "WY" => "Wyoming",
        other => return if other.is_empty() { "U.S. state".into() } else { other.to_string() },
    };
    name.to_string()
}

fn oif_legis_status(code: &str) -> &str {
    match code {
        "law" => "Became law",
        "agreed" => "Resolution agreed to",
        "to-exec" => "Passed both chambers, awaiting signature",
        "passed-one" => "Passed one chamber",
        "floor" => "Set for floor action",
        "calendar" => "On the calendar",
        "committee" => "In committee",
        "introduced" => "Introduced",
        "stalled" => "Stalled",
        "failed" => "Failed a vote",
        "vetoed" => "Vetoed",
        "died" => "Died at adjournment",
        other => other,
    }
}

fn oif_intl_status(code: &str) -> &str {
    match code {
        "in-force" => "In force",
        "partly-in-force" => "Partly in force",
        "in-progress" => "In progress",
        "proposed" => "Proposed",
        "adopted" => "Adopted",
        "stalled" => "Stalled",
        "failed" => "Failed",
        "withdrawn" => "Withdrawn",
        other => other,
    }
}

fn oif_legal_status(code: &str) -> &str {
    match code {
        "pending" => "Pending",
        "settled" => "Settled",
        "dismissed" => "Dismissed",
        "withdrawn" => "Withdrawn",
        "judgment-plaintiff" => "Judgment for plaintiff",
        "judgment-defendant" => "Judgment for defendant",
        "mixed-ruling" => "Mixed ruling",
        "on-appeal" => "On appeal",
        "injunction-granted" => "Injunction granted",
        "injunction-denied" => "Injunction denied",
        other => other,
    }
}

/// Open-source / open-weight impact from os.score (-2..2) or rated == false / null score.
fn oif_impact(v: &serde_json::Value) -> String {
    let rated = v.get("rated").and_then(|x| x.as_bool()).unwrap_or(true);
    let held = v.get("held").and_then(|x| x.as_bool()).unwrap_or(false);
    let score = v.get("os").and_then(|os| os.get("score")).and_then(|s| s.as_i64());
    let label = match score {
        _ if !rated || held => "not yet rated",
        Some(-2) => "direct threat",
        Some(-1) => "friction",
        Some(0) => "no material effect",
        Some(1) => "helpful",
        Some(2) => "champions open AI",
        _ => "not yet rated",
    };
    let mut s = format!("Open-source/open-weight AI: {label}");
    if label != "not yet rated"
        && v.get("openModels").and_then(|x| x.as_bool()) == Some(true)
    {
        s.push_str(" (an openly released model, dataset or code base is at issue)");
    }
    s
}

fn oif_sentence(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    let mut out = truncate_chars(t, 220);
    if !out.ends_with(['.', '!', '?', '…']) {
        out.push('.');
    }
    out
}

fn oif_summary(jurisdiction: &str, status: &str, v: &serde_json::Value, activity: Option<DateTime<Utc>>, detail: &str) -> String {
    let mut head = format!("{jurisdiction} · Status: {status} · {}", oif_impact(v));
    if let Some(d) = activity {
        head.push_str(&format!(" · Latest activity {}", d.format("%Y-%m-%d")));
    }
    head.push('.');
    let body = oif_sentence(detail);
    if body.is_empty() { head } else { format!("{head} {body}") }
}

fn oif_detail(v: &serde_json::Value) -> String {
    oif_str(v, "summary")
        .or_else(|| oif_str(v, "tagline"))
        .or_else(|| oif_str(v, "statusNote"))
        .unwrap_or("")
        .to_string()
}

fn oif_records(body: &str) -> Vec<serde_json::Value> {
    match serde_json::from_str::<serde_json::Value>(body.trim_start_matches('\u{feff}')) {
        Ok(serde_json::Value::Array(a)) => a,
        // Tolerate a future wrapper object such as {"items": [...]} / {"records": [...]}.
        Ok(serde_json::Value::Object(o)) => ["items", "records", "data", "results"]
            .iter()
            .find_map(|k| o.get(*k).and_then(|x| x.as_array()).cloned())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Parses one OIF data file. Records missing both an id and a title are skipped; any other
/// missing or oddly typed field falls back to a sensible default instead of failing the file.
pub fn parse_oif_dataset(dataset: OifDataset, body: &str) -> Vec<OifEntry> {
    oif_records(body)
        .iter()
        .filter(|r| r.is_object())
        .filter_map(|r| {
            let (title, url, jurisdiction, status, activity) = match dataset {
                OifDataset::Federal => {
                    let key = oif_str(r, "key")?;
                    let name = oif_str(r, "title").or_else(|| oif_str(r, "fullTitle")).unwrap_or(key);
                    let title = match oif_str(r, "cite") {
                        Some(c) => format!("{c} · {name}"),
                        None => name.to_string(),
                    };
                    let status = oif_str(r, "statusLabel")
                        .map(str::to_string)
                        .or_else(|| oif_str(r, "status").map(|s| oif_legis_status(s).to_string()))
                        .unwrap_or_else(|| "Unknown".into());
                    let activity = r
                        .get("latest")
                        .and_then(|l| l.as_array())
                        .and_then(|l| l.first())
                        .and_then(|d| d.as_str())
                        .and_then(oif_iso_date)
                        .or_else(|| oif_date_field(r, "intro"));
                    (title, format!("{OIF_SITE}/federal?bill={}", oif_encode(key)), "US Federal".to_string(), status, activity)
                }
                OifDataset::States => {
                    let id = oif_str(r, "id")?;
                    let st = oif_str(r, "st").unwrap_or("");
                    let name = oif_str(r, "short").or_else(|| oif_str(r, "title")).unwrap_or(id);
                    let prefix = [st, oif_str(r, "num").unwrap_or("")]
                        .iter()
                        .filter(|p| !p.is_empty())
                        .copied()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let title = if prefix.is_empty() { name.to_string() } else { format!("{prefix} · {name}") };
                    let status = oif_str(r, "label")
                        .or_else(|| oif_str(r, "statusText"))
                        .map(str::to_string)
                        .or_else(|| oif_str(r, "code").map(|s| oif_legis_status(s).to_string()))
                        .unwrap_or_else(|| "Unknown".into());
                    let activity = oif_date_field(r, "last").or_else(|| oif_date_field(r, "intro")).or_else(|| {
                        r.get("year").and_then(|y| y.as_i64()).and_then(|y| {
                            chrono::NaiveDate::from_ymd_opt(y as i32, 1, 1)
                                .and_then(|d| d.and_hms_opt(0, 0, 0))
                                .map(|n| n.and_utc())
                        })
                    });
                    let jurisdiction = if st.is_empty() { "U.S. state".to_string() } else { oif_state_name(st) };
                    (title, format!("{OIF_SITE}/states?bill={}", oif_encode(id)), jurisdiction, status, activity)
                }
                OifDataset::Intl => {
                    let id = oif_str(r, "id")?;
                    let jur = oif_str(r, "jur").unwrap_or("").to_ascii_uppercase();
                    let name = oif_str(r, "title").or_else(|| oif_str(r, "short")).unwrap_or(id);
                    let jurisdiction = match jur.as_str() {
                        "CN" => "China",
                        "EU" => "European Union",
                        "UK" => "United Kingdom",
                        "" => "International",
                        other => other,
                    }
                    .to_string();
                    let status = oif_str(r, "status").map(|s| oif_intl_status(s).to_string()).unwrap_or_else(|| "Unknown".into());
                    let activity = oif_date_field(r, "lastEvent")
                        .or_else(|| {
                            ["inForce", "adopted", "proposed"]
                                .iter()
                                .filter_map(|k| oif_date_field(r, k))
                                .max()
                        })
                        .or_else(|| oif_date_field(r, "start"));
                    let j = if jur.is_empty() { String::new() } else { format!("j={}&", jur.to_ascii_lowercase()) };
                    (name.to_string(), format!("{OIF_SITE}/intl?{j}id={}", oif_encode(id)), jurisdiction, status, activity)
                }
                OifDataset::Legal => {
                    let id = oif_str(r, "id")?;
                    let name = oif_str(r, "short").or_else(|| oif_str(r, "caption")).unwrap_or(id);
                    let level = match oif_str(r, "level") {
                        Some("federal") => "US Litigation (federal court)",
                        Some("state") => "US Litigation (state court)",
                        _ => "US Litigation",
                    };
                    let jurisdiction = match oif_str(r, "courtCode").or_else(|| oif_str(r, "court")) {
                        Some(c) => format!("{level}: {c}"),
                        None => level.to_string(),
                    };
                    let status = oif_str(r, "status").map(|s| oif_legal_status(s).to_string()).unwrap_or_else(|| "Unknown".into());
                    let activity = oif_date_field(r, "lastEvent").or_else(|| oif_date_field(r, "filed"));
                    (name.to_string(), format!("{OIF_SITE}/legal?case={}", oif_encode(id)), jurisdiction, status, activity)
                }
            };
            let summary = oif_summary(&jurisdiction, &status, r, activity, &oif_detail(r));
            Some(OifEntry {
                entry: ParsedEntry { title: strip_html(&title), url, summary, published: activity },
                activity,
            })
        })
        .collect()
}

/// Merges the four OIF datasets, newest legislative/legal activity first (undated last).
pub fn merge_oif_entries(mut all: Vec<OifEntry>) -> Vec<ParsedEntry> {
    all.sort_by(|a, b| b.activity.cmp(&a.activity).then_with(|| a.entry.url.cmp(&b.entry.url)));
    let mut seen = std::collections::HashSet::new();
    all.into_iter().filter(|e| seen.insert(e.entry.url.clone())).map(|e| e.entry).collect()
}

// ---------------------------------------------------------------------------
// Poller
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct FeedRefreshResult {
    pub feed_id: String,
    pub kind: String,
    /// updated | not_modified | error | skipped_policy_opt_out
    pub status: String,
    pub items: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RefreshReport {
    pub policy_enabled: bool,
    pub feeds: Vec<FeedRefreshResult>,
    pub policy_feeds_skipped: usize,
}

pub struct NewsPoller {
    pub feeds: Vec<NewsFeedConfig>,
    fetcher: Arc<dyn FeedFetcher>,
}

impl NewsPoller {
    pub fn new(feeds: Vec<NewsFeedConfig>, fetcher: Arc<dyn FeedFetcher>) -> Self {
        Self { feeds, fetcher }
    }

    pub fn with_starter_feeds(fetcher: Arc<dyn FeedFetcher>) -> Self {
        Self::new(starter_feeds(), fetcher)
    }

    /// Poller configured from OmogConfig (respects per-feed enable/disable overrides and custom feeds).
    /// Keeps user-enabled policy feeds in the list so refresh() accurately reports policy_feeds_skipped
    /// while still enforcing zero network calls when policy_enabled == false.
    pub fn for_config(cfg: &crate::config::OmogConfig, fetcher: Arc<dyn FeedFetcher>) -> Self {
        let feeds: Vec<NewsFeedConfig> = resolve_feeds_for_config(cfg)
            .into_iter()
            .filter(|r| r.user_enabled)
            .map(|mut r| {
                r.config.enabled = true;
                r.config
            })
            .collect();
        Self::new(feeds, fetcher)
    }

    /// Polls the OIF AI Legislation Tracker: fetches its four public JSON files
    /// (federal bills, state measures, legislation abroad, US litigation), merges them
    /// newest activity first, and stores every record under one source name so the
    /// 15-per-source browse cap applies to the flagship source as a whole.
    /// A file that fails to download is reported but does not discard the others;
    /// the feed is an error only when no file could be read.
    async fn refresh_oif(&self, db: &Database, feed: &NewsFeedConfig) -> Result<FeedRefreshResult> {
        let kind = feed.kind.as_str();
        let mut all: Vec<OifEntry> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut ok_files = 0;
        for dataset in OifDataset::ALL {
            let req = FetchRequest { url: dataset.data_url(), etag: None, last_modified: None };
            match self.fetcher.fetch(&req).await {
                Ok(FetchResponse::Body { body, .. }) => {
                    ok_files += 1;
                    all.extend(parse_oif_dataset(dataset, &body));
                }
                Ok(FetchResponse::NotModified) => ok_files += 1,
                Err(e) => errors.push(e.to_string()),
            }
        }
        if ok_files == 0 {
            let msg = errors.join("; ");
            let _ = db.record_news_feed_status(&feed.id, "error", Some(&msg), 0);
            return Ok(FeedRefreshResult {
                feed_id: feed.id.clone(),
                kind: kind.into(),
                status: "error".into(),
                items: 0,
                error: Some(msg),
            });
        }
        let now = Utc::now().to_rfc3339();
        let mut n = 0;
        for e in merge_oif_entries(all).iter().filter(|e| feed.passes_filter(&e.title, &e.summary)) {
            let mut item = NewsItem {
                id: stable_id(kind, &e.url, &e.title),
                kind: kind.into(),
                source: feed.name.clone(),
                title: e.title.clone(),
                url: e.url.clone(),
                summary: e.summary.clone(),
                // Undated records sort last instead of floating to the top as "just fetched".
                published_ts: e.published.map(|d| d.to_rfc3339()).unwrap_or_else(|| "1970-01-01T00:00:00+00:00".into()),
                is_breaking: false,
                read_at: None,
                fetched_ts: now.clone(),
            };
            normalize_news_item(&mut item);
            db.upsert_news_item(&item)?;
            n += 1;
        }
        let partial = (!errors.is_empty()).then(|| errors.join("; "));
        let _ = db.record_news_feed_status(&feed.id, "ok", partial.as_deref(), n);
        Ok(FeedRefreshResult {
            feed_id: feed.id.clone(),
            kind: kind.into(),
            status: "updated".into(),
            items: n,
            error: partial,
        })
    }

    /// Polls every allowed feed once, using stored ETags / Last-Modified validators.
    pub async fn refresh(&self, db: &Database, policy_enabled: bool) -> Result<RefreshReport> {
        let allowed = feeds_to_poll(&self.feeds, policy_enabled);
        let skipped = self
            .feeds
            .iter()
            .filter(|f| !policy_enabled && f.kind == NewsKind::Policy)
            .count();
        let mut results = Vec::new();
        for feed in allowed {
            // Defense in depth: never contact a policy feed while the opt-in is off.
            if feed.kind == NewsKind::Policy && !policy_enabled {
                continue;
            }
            let cache = db.get_news_feed_cache_for_url(&feed.id, &feed.url)?;
            let req = FetchRequest {
                url: feed.url.clone(),
                etag: if feed.supports_etag { cache.as_ref().and_then(|c| c.0.clone()) } else { None },
                last_modified: if feed.supports_last_modified { cache.as_ref().and_then(|c| c.1.clone()) } else { None },
            };
            let kind = feed.kind.as_str();
            if feed.id == OIF_FEED_ID {
                results.push(self.refresh_oif(db, &feed).await?);
                continue;
            }
            match self.fetcher.fetch(&req).await {
                Ok(FetchResponse::NotModified) => {
                    let _ = db.record_news_feed_status(&feed.id, "ok", None, 0);
                    results.push(FeedRefreshResult {
                        feed_id: feed.id.clone(),
                        kind: kind.into(),
                        status: "not_modified".into(),
                        items: 0,
                        error: None,
                    });
                }
                Ok(FetchResponse::Body { body, etag, last_modified }) => {
                    let now = Utc::now().to_rfc3339();
                    let entries = parse_feed(&body);
                    let mut n = 0;
                    for e in entries.iter().filter(|e| feed.passes_filter(&e.title, &e.summary)) {
                        let mut item = NewsItem {
                            id: stable_id(kind, &e.url, &e.title),
                            kind: kind.into(),
                            source: feed.name.clone(),
                            title: e.title.clone(),
                            url: e.url.clone(),
                            summary: e.summary.clone(),
                            published_ts: e.published.map(|d| d.to_rfc3339()).unwrap_or_else(|| now.clone()),
                            is_breaking: looks_breaking(&e.title),
                            read_at: None,
                            fetched_ts: now.clone(),
                        };
                        // Store human-readable links/summaries (e.g. OpenFace API JSON → HF page).
                        normalize_news_item(&mut item);
                        db.upsert_news_item(&item)?;
                        n += 1;
                    }
                    db.set_news_feed_cache_for_url(&feed.id, &feed.url, etag.as_deref(), last_modified.as_deref())?;
                    let _ = db.record_news_feed_status(&feed.id, "ok", None, n);
                    results.push(FeedRefreshResult {
                        feed_id: feed.id.clone(),
                        kind: kind.into(),
                        status: "updated".into(),
                        items: n,
                        error: None,
                    });
                }
                Err(e) => {
                    let msg = e.to_string();
                    let _ = db.record_news_feed_status(&feed.id, "error", Some(&msg), 0);
                    results.push(FeedRefreshResult {
                        feed_id: feed.id.clone(),
                        kind: kind.into(),
                        status: "error".into(),
                        items: 0,
                        error: Some(msg),
                    });
                }
            }
        }
        Ok(RefreshReport {
            policy_enabled,
            feeds: results,
            policy_feeds_skipped: skipped,
        })
    }
}

// ---------------------------------------------------------------------------
// Human-readable news normalization (DBS-60)
// ---------------------------------------------------------------------------
//
// Some listing feeds link to machine endpoints instead of web pages. The OpenFace
// RSS feed links every item to https://openface.co/api/v1/repos/{model|dataset}/…,
// which serves raw openface.manifest.v1 JSON. Some GitHub release entries carry
// release-automation JSON as their notes. Normalization rewrites such links to the
// matching human-readable page (the upstream Hugging Face repo) and turns JSON
// summaries into a short readable line. It runs when items are stored AND when they
// are read back, so rows already saved in older databases display correctly without
// any database rewrite.

/// Splits an absolute http(s) URL into (scheme, host_lowercase, path, query).
fn split_http_url(url: &str) -> Option<(&str, String, &str, &str)> {
    let u = url.trim();
    let (scheme, rest) = match u.strip_prefix("https://") {
        Some(r) => ("https", r),
        None => ("http", u.strip_prefix("http://")?),
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..host_end].to_ascii_lowercase();
    let tail = &rest[host_end..];
    let tail = tail.split('#').next().unwrap_or(tail);
    let (path, query) = match tail.find('?') {
        Some(i) => (&tail[..i], &tail[i + 1..]),
        None => (tail, ""),
    };
    Some((scheme, host, path, query))
}

fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name && !v.is_empty()).then(|| v.to_string())
    })
}

/// OpenFace repo API link → (repo_type, repo_id, subset).
/// e.g. https://openface.co/api/v1/repos/dataset/HuggingFaceFW/fineweb-2?subset=isl_Latn
fn parse_openface_repo_url(url: &str) -> Option<(String, String, Option<String>)> {
    let (_, host, path, query) = split_http_url(url)?;
    if host != "openface.co" && host != "www.openface.co" {
        return None;
    }
    let rest = path.strip_prefix("/api/")?;
    // Accept /api/v1/repos/… and /api/repos/….
    let rest = rest.strip_prefix("v1/").unwrap_or(rest);
    let rest = rest.strip_prefix("repos/")?;
    let mut parts = rest.trim_end_matches('/').splitn(2, '/');
    let repo_type = parts.next()?.to_ascii_lowercase();
    if repo_type != "model" && repo_type != "dataset" {
        return None;
    }
    let mut repo_id = parts.next()?.trim_end_matches('/').to_string();
    // Drop trailing API actions such as /torrent or /manifest.json.
    for suffix in ["/torrent", "/manifest.json", "/manifest"] {
        if let Some(s) = repo_id.strip_suffix(suffix) {
            repo_id = s.to_string();
        }
    }
    if repo_id.is_empty() || repo_id.split('/').any(|p| p.is_empty()) {
        return None;
    }
    Some((repo_type, repo_id, query_param(query, "subset")))
}

/// True when a URL points at machine-readable data rather than a web page.
pub fn is_machine_readable_url(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() {
        return false;
    }
    if u.starts_with("magnet:") {
        return true;
    }
    let Some((_, host, path, _)) = split_http_url(u) else {
        return true; // not an http(s) link
    };
    let p = path.to_ascii_lowercase();
    if host == "openface.co" || host == "www.openface.co" {
        return p.starts_with("/api/") || p.starts_with("/ws/");
    }
    if host == "api.github.com" {
        return true;
    }
    p.starts_with("/api/")
        || p.contains("/api/")
        || p.ends_with(".json")
        || p.ends_with(".jsonl")
        || p.ends_with(".xml")
        || p.ends_with(".rss")
        || p.ends_with(".atom")
        || p.ends_with(".torrent")
}

fn huggingface_page(repo_type: &str, repo_id: &str) -> String {
    if repo_type == "dataset" {
        format!("https://huggingface.co/datasets/{repo_id}")
    } else {
        format!("https://huggingface.co/{repo_id}")
    }
}

/// Resolves a stored/feed item URL to a human-readable web page.
/// Returns an empty string when the link is machine-readable and no page can be derived
/// (the UI then shows Read More as inert instead of opening raw data).
pub fn human_readable_news_url(url: &str, kind: &str, title: &str) -> String {
    let u = url.trim();
    if let Some((repo_type, repo_id, _)) = parse_openface_repo_url(u) {
        return huggingface_page(&repo_type, &repo_id);
    }
    if !is_machine_readable_url(u) {
        return u.to_string();
    }
    // Generic machine link: if the story is a hub listing named "owner/repo", use its HF page.
    let t = title.split(" [").next().unwrap_or(title).trim();
    let looks_like_repo =
        t.split('/').count() == 2 && !t.contains(' ') && t.split('/').all(|p| !p.is_empty());
    if looks_like_repo && (kind == "models" || kind == "datasets") {
        let repo_type = if kind == "datasets" { "dataset" } else { "model" };
        return huggingface_page(repo_type, t);
    }
    String::new()
}

fn json_scalar_field(s: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    while let Some(rel) = s[from..].find(&pat) {
        let i = from + rel + pat.len();
        let rest = s[i..].trim_start();
        if let Some(v) = rest.strip_prefix(':') {
            let v = v.trim_start();
            if let Some(v) = v.strip_prefix('"') {
                let end = v.find('"').unwrap_or(v.len());
                return Some(v[..end].to_string());
            }
            let end = v.find([',', '}', ' ']).unwrap_or(v.len());
            return Some(v[..end].to_string());
        }
        from = i;
    }
    None
}

/// True when text is (or starts as) a JSON object/array, e.g. release-automation metadata.
fn looks_like_json_blob(s: &str) -> bool {
    let t = s.trim();
    (t.starts_with('{') && t[1..].trim_start().starts_with('"'))
        || (t.starts_with('[') && t[1..].trim_start().starts_with('{'))
}

fn describe_json_release(summary: &str, title: &str) -> String {
    let mut bits: Vec<String> = Vec::new();
    if let Some(k) = json_scalar_field(summary, "kind") {
        bits.push(k);
    }
    if let Some(v) = json_scalar_field(summary, "version") {
        bits.push(format!("version {v}"));
    }
    if let Some(a) = json_scalar_field(summary, "attempt") {
        bits.push(format!("attempt {a}"));
    }
    if let Some(c) = json_scalar_field(summary, "commit") {
        bits.push(format!("commit {}", c.chars().take(12).collect::<String>()));
    }
    let tag = title.trim();
    if bits.is_empty() {
        format!("Release {tag}: automation metadata only. Open Read More for the release page.")
    } else {
        format!(
            "Release {tag} ({}). Automation metadata only; open Read More for the release page.",
            bits.join(", ")
        )
    }
}

/// OpenFace listing descriptions look like
/// "Summary text — Type: dataset | Tier: 1 | Seeders: 7 | Health: vulnerable | License: odc-by | Files: 26".
fn tidy_openface_summary(summary: &str, subset: Option<&str>) -> String {
    let mut parts: Vec<String> = summary
        .split(" | ")
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    // Drop tag dumps if a feed ever includes them (manifests can list hundreds of tags).
    parts.retain(|p| !p.to_ascii_lowercase().starts_with("tags:"));
    let mut text = parts.join(" · ");
    text = text.replace("Type: dataset", "Type: Dataset").replace("Type: model", "Type: Model");
    if let Some(sub) = subset
        && !text.contains(sub)
    {
        text = if text.is_empty() { format!("Subset {sub}") } else { format!("Subset {sub} · {text}") };
    }
    text
}

/// Normalizes one news item in place (URL → human-readable page, summary → readable text).
/// Idempotent: running it twice yields the same result.
pub fn normalize_news_item(item: &mut NewsItem) {
    let openface = parse_openface_repo_url(&item.url);
    if let Some((repo_type, repo_id, subset)) = &openface {
        item.summary = tidy_openface_summary(&item.summary, subset.as_deref());
        if item.summary.trim().is_empty() {
            let label = if repo_type == "dataset" { "Dataset" } else { "Model" };
            item.summary = format!("{label} {repo_id} on Hugging Face.");
        }
    }
    item.url = human_readable_news_url(&item.url, &item.kind, &item.title);
    if looks_like_json_blob(&item.summary) {
        item.summary = describe_json_release(&item.summary, &item.title);
    }
}

#[cfg(test)]
mod entity_boundary_tests {
    #[test]
    fn decode_entities_handles_multibyte_chars_near_ampersand() {
        let out = super::decode_entities("Tom & “quoted” &amp; Jerry &");
        assert!(out.contains("“quoted”"));
        assert!(out.contains("& Jerry"));
    }
}

#[cfg(test)]
mod human_readable_tests {
    use super::*;
    use crate::db::NewsItem;

    fn item(kind: &str, title: &str, url: &str, summary: &str) -> NewsItem {
        NewsItem {
            id: "n".into(),
            kind: kind.into(),
            source: "s".into(),
            title: title.into(),
            url: url.into(),
            summary: summary.into(),
            published_ts: "2026-12-23T00:00:00Z".into(),
            is_breaking: false,
            read_at: None,
            fetched_ts: "2026-12-23T00:00:00Z".into(),
        }
    }

    #[test]
    fn openface_dataset_api_links_resolve_to_hugging_face_dataset_pages() {
        assert_eq!(
            human_readable_news_url(
                "https://openface.co/api/v1/repos/dataset/HuggingFaceFW/fineweb-2?subset=isl_Latn",
                "datasets",
                "HuggingFaceFW/fineweb-2 [isl_Latn]"
            ),
            "https://huggingface.co/datasets/HuggingFaceFW/fineweb-2"
        );
        assert_eq!(
            human_readable_news_url("https://openface.co/api/v1/repos/dataset/cais/mmlu", "datasets", "cais/mmlu"),
            "https://huggingface.co/datasets/cais/mmlu"
        );
    }

    #[test]
    fn openface_model_api_links_resolve_to_hugging_face_model_pages() {
        assert_eq!(
            human_readable_news_url("https://openface.co/api/v1/repos/model/google/gemma-4-31B-it", "models", "google/gemma-4-31B-it"),
            "https://huggingface.co/google/gemma-4-31B-it"
        );
        assert_eq!(
            human_readable_news_url("https://openface.co/api/v1/repos/model/google/gemma-4-31B-it/torrent", "models", "x"),
            "https://huggingface.co/google/gemma-4-31B-it"
        );
    }

    #[test]
    fn human_pages_across_all_four_categories_are_left_alone() {
        for (kind, url) in [
            ("models", "https://huggingface.co/blog/some-post"),
            ("models", "https://nostrface.co/model/6352431a71c95104c16f77098bb0bb2c9ba46cdf"),
            ("tools", "https://github.com/ggml-org/llama.cpp/releases/tag/b13594"),
            ("datasets", "https://academictorrents.com/details/803cefa172910b49a34bd3f9154c19d0efc8d84f"),
            ("datasets", "https://nostrface.co/model/ea4757dccfc5cf6d0e3c4a31a3bbe31fa3cfe281"),
            ("policy", "https://www.federalregister.gov/documents/2026/12/23/2026-26205/whistleblower-incentives-and-protections"),
            ("policy", "https://www.eff.org/deeplinks/2026/12/example"),
        ] {
            assert_eq!(human_readable_news_url(url, kind, "title"), url, "{kind}");
            assert!(!is_machine_readable_url(url), "{url}");
        }
        assert_eq!(human_readable_news_url("", "models", "t"), "");
    }

    #[test]
    fn generic_machine_links_never_survive() {
        // Hub listing named owner/repo → HF page by category.
        assert_eq!(
            human_readable_news_url("https://example.org/api/v1/foo.json", "datasets", "allenai/tulu-3"),
            "https://huggingface.co/datasets/allenai/tulu-3"
        );
        assert_eq!(
            human_readable_news_url("https://example.org/manifest.json", "models", "org/model"),
            "https://huggingface.co/org/model"
        );
        // Otherwise the link is dropped so Read More stays inert.
        for (kind, url) in [
            ("tools", "https://api.github.com/repos/x/y/releases/1"),
            ("policy", "https://example.gov/api/v1/documents.rss?x=1"),
            ("tools", "https://example.com/release-notes.json"),
            ("datasets", "magnet:?xt=urn:btih:abc"),
        ] {
            assert_eq!(human_readable_news_url(url, kind, "Some headline"), "", "{url}");
        }
    }

    #[test]
    fn openface_feed_entries_are_parsed_and_normalized_for_datasets() {
        let xml = r#"<?xml version="1.0"?><rss><channel>
<item><title>HuggingFaceFW/fineweb-2 [isl_Latn]</title><link>https://openface.co/api/v1/repos/dataset/HuggingFaceFW/fineweb-2?subset=isl_Latn</link><description>Subset isl_Latn — Multilingual open pretraining corpus. — Type: dataset | Tier: 1 | Seeders: 7 | Health: vulnerable | License: odc-by | Files: 26</description></item>
<item><title>cais/mmlu</title><link>https://openface.co/api/v1/repos/dataset/cais/mmlu</link><description>Type: dataset | Tier: 1 | Seeders: 4 | Health: vulnerable | License: mit | Files: 181</description></item>
</channel></rss>"#;
        let entries = parse_feed(xml);
        assert_eq!(entries.len(), 2);
        let mut a = item("datasets", &entries[0].title, &entries[0].url, &entries[0].summary);
        normalize_news_item(&mut a);
        assert_eq!(a.url, "https://huggingface.co/datasets/HuggingFaceFW/fineweb-2");
        assert_eq!(
            a.summary,
            "Subset isl_Latn — Multilingual open pretraining corpus. — Type: Dataset · Tier: 1 · Seeders: 7 · Health: vulnerable · License: odc-by · Files: 26"
        );
        let mut b = item("datasets", &entries[1].title, &entries[1].url, &entries[1].summary);
        normalize_news_item(&mut b);
        assert_eq!(b.url, "https://huggingface.co/datasets/cais/mmlu");
        assert_eq!(b.summary, "Type: Dataset · Tier: 1 · Seeders: 4 · Health: vulnerable · License: mit · Files: 181");
    }

    #[test]
    fn json_release_metadata_summaries_become_readable_text() {
        let mut rc = item(
            "tools",
            "rc.1-v1.1.0",
            "https://github.com/NousResearch/hermes-agent/releases/tag/rc.1-v1.1.0",
            r#"{"attempt":1,"autopublish":false,"claimEpoch":1797977256,"commit":"0e…"#,
        );
        normalize_news_item(&mut rc);
        assert_eq!(rc.url, "https://github.com/NousResearch/hermes-agent/releases/tag/rc.1-v1.1.0");
        assert!(!rc.summary.contains('{'), "{}", rc.summary);
        assert!(rc.summary.contains("attempt 1"), "{}", rc.summary);
        let mut canary = item(
            "tools",
            "canary.20261223T064618Z-v1.0.8",
            "https://github.com/NousResearch/hermes-agent/releases/tag/canary.20261223T064618Z-v1.0.8",
            r#"{"commit":"c080d3496615cbee89c848b52b0157eb52354ed4","kind":"canary",…"#,
        );
        normalize_news_item(&mut canary);
        assert!(canary.summary.contains("canary") && canary.summary.contains("commit c080d3496615"), "{}", canary.summary);
        // Bracketed changelog headlines are not JSON.
        let mut v = item("tools", "v0.36.0rc1", "https://github.com/vllm-project/vllm/releases/tag/v0.36.0rc1", "[CI/Build] Backport CUDA release runtime locks");
        normalize_news_item(&mut v);
        assert_eq!(v.summary, "[CI/Build] Backport CUDA release runtime locks");
    }

    #[test]
    fn normalization_is_idempotent() {
        let mut a = item(
            "datasets",
            "HuggingFaceFW/fineweb-2 [isl_Latn]",
            "https://openface.co/api/v1/repos/dataset/HuggingFaceFW/fineweb-2?subset=isl_Latn",
            "Type: dataset | Tier: 1 | Seeders: 7",
        );
        normalize_news_item(&mut a);
        let once = a.clone();
        normalize_news_item(&mut a);
        assert_eq!(a.url, once.url);
        assert_eq!(a.summary, once.summary);
    }

    #[test]
    fn openface_json_feed_and_swarmfinder_atom_parse_cleanly() {
        let of_json = r#"{
            "version": "https://jsonfeed.org/version/1.1",
            "title": "OpenFace Verified AI Archive Feed",
            "items": [
                {
                    "id": "urn:openface:1",
                    "url": "https://openface.co/models/google/gemma-4-26B-A4B-it",
                    "external_url": "magnet:?xt=urn:btih:070392006e62a9ff2f9322f823a8094c3d15d173",
                    "title": "google/gemma-4-26B-A4B-it",
                    "summary": "Google Gemma 4 26B MoE.",
                    "date_published": "2026-12-10T22:32:20Z",
                    "_openface": { "repo_id": "google/gemma-4-26B-A4B-it", "repo_type": "model" }
                },
                {
                    "id": "urn:openface:2",
                    "url": "https://openface.co/api/v1/repos/dataset/cais/mmlu",
                    "external_url": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
                    "title": "cais/mmlu",
                    "summary": "MMLU benchmark.",
                    "date_published": "2026-11-15T10:00:00Z",
                    "_openface": { "repo_id": "cais/mmlu", "repo_type": "dataset" }
                }
            ]
        }"#;
        let entries = parse_feed(of_json);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].url, "https://openface.co/models/google/gemma-4-26B-A4B-it");
        assert_eq!(entries[0].published.unwrap().to_rfc3339(), "2026-12-10T22:32:20+00:00");
        assert_eq!(entries[1].url, "https://huggingface.co/datasets/cais/mmlu");

        let sf_atom = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Popular models</title>
  <entry>
    <id>https://swarm.qcai.uk/feeds/popular#1</id>
    <title>mistralai/NemoChonk-Nano-95B-A7B-Preview</title>
    <link href="https://swarm.qcai.uk/?q=mistralai%2FNemoChonk-Nano-95B-A7B-Preview"/>
    <link rel="related" href="magnet:?xt=urn:btih:2300356313d680587c85537f8f58f04e8ef73f67"/>
    <updated>2026-12-24T15:44:36Z</updated>
    <summary>140 seeders across 3 hubs</summary>
  </entry>
</feed>"#;
        let sf = parse_feed(sf_atom);
        assert_eq!(sf.len(), 1);
        assert_eq!(sf[0].url, "https://swarm.qcai.uk/?q=mistralai%2FNemoChonk-Nano-95B-A7B-Preview");
        assert!(!sf[0].url.starts_with("magnet:"));
    }

    #[test]
    fn feed_url_upgrade_invalidates_stale_etag_cache() {
        let db = Database::open_in_memory().unwrap();
        db.set_news_feed_cache_for_url(
            "nostrface-listings",
            "https://nostrface.co/feed.xml",
            Some("old-etag"),
            None,
        )
        .unwrap();
        assert!(db
            .get_news_feed_cache_for_url("nostrface-listings", "https://nostrface.co/feed.xml")
            .unwrap()
            .is_some());
        assert!(db
            .get_news_feed_cache_for_url("nostrface-listings", "https://nostrface.co/feed.xml?type=model")
            .unwrap()
            .is_none());
    }
}


#[cfg(test)]
mod oif_tests {
    use super::*;
    use crate::db::{Database, NewsQuery, NEWS_BROWSE_PER_SOURCE_CAP};

    // Fixtures trimmed from the live files fetched on Dec 24, 2026 (field names and shapes unchanged).
    const BILLS: &str = r#"[
      {"key":"119-hr6207","cite":"H.R. 6207","title":"Chip EQUIP Act","latest":["2026-12-22","Passed Senate"],"intro":"2025-11-20","status":"to-exec","statusLabel":"Passed both chambers","summary":"Commerce must write into CHIPS Act funding agreements a 10-year ban on chip tools from a foreign entity of concern.","rated":true,"os":{"score":0}},
      {"key":"119-hr10768","cite":"H.R. 10768","title":"Office of AI and Emerging Technology Threats (EOP)","latest":["2026-10-09","Referred"],"intro":"2026-10-09","status":"introduced","statusLabel":"Introduced; referred to committee","summary":"Would establish an Office of AI Threats.","rated":false,"os":{"score":null}},
      {"title":"record without a key is skipped"}
    ]"#;
    const STATES: &str = r#"[
      {"id":"CA2023000S1047","title":"Safe and Secure Innovation","short":"Safe and Secure Innovation for Frontier AI Models Act (SB 1047)","st":"CA","num":"S 1047","intro":"","last":"","year":2024,"status":"vetoed","label":"","statusText":"Vetoed (State Net status on Dec 20, 2026)","code":"vetoed","summary":"Developers of covered models must adopt a safety protocol.","rated":true,"os":{"score":-2}},
      {"id":"NJ2026000A5090","title":"Generative AI Accountability","st":"NJ","num":"A 5090","intro":"2026-02-01","last":"2026-12-10","year":2026,"status":"pending","label":"","statusText":"Pending - Assembly","code":"introduced","summary":"Relates to generative AI accountability.","rated":true,"os":{"score":-1}},
      {"id":"AK2025000S2","title":"Deepfake Disclosure","st":"AK","num":"S 2","intro":"2025-01-10","last":"2025-01-21","year":2025,"status":"died","label":"","statusText":"Failed - Adjourned","code":"died","summary":"Relates to election deepfakes.","rated":false,"os":null}
    ]"#;
    const INTL: &str = r#"[
      {"id":"uk-artificial-superintelligence-international-coordination-bill","title":"Artificial Superintelligence (International Coordination) Bill","jur":"UK","lastEvent":"2026-12-15","start":"2026-12-15","status":"in-progress","summary":"Private member's presentation bill.","os":{"score":null}},
      {"id":"cn-ai-law-draft","title":"Artificial Intelligence Law of the People's Republic of China (draft)","jur":"CN","lastEvent":"2026-12-21","start":"2025-01-01","status":"in-progress","summary":"A comprehensive national AI statute.","os":{"score":null}},
      {"id":"eu-quality-jobs-act","title":"Quality Jobs Act","jur":"EU","lastEvent":"2026-12-15","start":"2025-01-01","status":"proposed","summary":"Workplace directive.","os":{"score":0}}
    ]"#;
    const LEGAL: &str = r#"[
      {"id":"umg-recordings-v-distrokid-ddel-2026","short":"UMG v. DistroKid","caption":"UMG Recordings, Inc., et al. v. DistroKid, LLC, et al.","lastEvent":"2026-12-21","filed":"2026-09-15","status":"pending","summary":"UMG labels allege DistroKid delivers mass-produced AI tracks.","os":{"score":0},"openModels":false,"level":"federal","courtCode":"D. Del."},
      {"id":"sullivan-v-meta-ndcal-2026","short":"Sullivan v. Meta (textbook authors)","caption":"Sullivan v. Meta Platforms, Inc.","lastEvent":null,"filed":null,"status":"pending","summary":"Textbook authors allege Meta trained on copyrighted materials.","os":{"score":-1},"openModels":true,"level":"federal","courtCode":"N.D. Cal."}
    ]"#;

    fn all_entries() -> Vec<OifEntry> {
        let mut v = Vec::new();
        v.extend(parse_oif_dataset(OifDataset::Federal, BILLS));
        v.extend(parse_oif_dataset(OifDataset::States, STATES));
        v.extend(parse_oif_dataset(OifDataset::Intl, INTL));
        v.extend(parse_oif_dataset(OifDataset::Legal, LEGAL));
        v
    }

    fn find<'a>(items: &'a [ParsedEntry], needle: &str) -> &'a ParsedEntry {
        items.iter().find(|e| e.url.contains(needle)).unwrap_or_else(|| panic!("missing {needle}"))
    }

    #[test]
    fn oif_all_four_schemas_parse_with_jurisdiction_status_and_open_weight_impact() {
        let bills = parse_oif_dataset(OifDataset::Federal, BILLS);
        assert_eq!(bills.len(), 2, "record without key skipped, file still parses");
        let b = &bills[0].entry;
        assert_eq!(b.title, "H.R. 6207 · Chip EQUIP Act");
        assert_eq!(b.url, "https://legislationtracker.ai/federal?bill=119-hr6207");
        assert!(b.summary.starts_with("US Federal · Status: Passed both chambers · Open-source/open-weight AI: no material effect · Latest activity 2026-12-22."), "{}", b.summary);
        assert!(bills[1].entry.summary.contains("Open-source/open-weight AI: not yet rated"));

        let states = parse_oif_dataset(OifDataset::States, STATES);
        assert_eq!(states.len(), 3);
        let s = &states[0].entry;
        assert_eq!(s.title, "CA S 1047 · Safe and Secure Innovation for Frontier AI Models Act (SB 1047)");
        assert_eq!(s.url, "https://legislationtracker.ai/states?bill=CA2023000S1047");
        assert!(s.summary.starts_with("California · Status: Vetoed (State Net status on Dec 20, 2026) · Open-source/open-weight AI: direct threat"), "{}", s.summary);
        // No action dates: falls back to the list year (2024-01-01), never "now".
        assert_eq!(states[0].activity.map(|d| d.to_rfc3339()), Some("2024-01-01T00:00:00+00:00".into()));
        assert!(states[1].entry.summary.starts_with("New Jersey · Status: Pending - Assembly · Open-source/open-weight AI: friction · Latest activity 2026-12-10."));
        assert!(states[2].entry.summary.starts_with("Alaska · Status: Failed - Adjourned · Open-source/open-weight AI: not yet rated"));

        let intl = parse_oif_dataset(OifDataset::Intl, INTL);
        assert_eq!(intl.len(), 3);
        assert_eq!(intl[0].entry.url, "https://legislationtracker.ai/intl?j=uk&id=uk-artificial-superintelligence-international-coordination-bill");
        assert!(intl[0].entry.summary.starts_with("United Kingdom · Status: In progress · Open-source/open-weight AI: not yet rated · Latest activity 2026-12-15."));
        assert_eq!(intl[1].entry.url, "https://legislationtracker.ai/intl?j=cn&id=cn-ai-law-draft");
        assert!(intl[1].entry.summary.starts_with("China · "));
        assert!(intl[2].entry.summary.starts_with("European Union · Status: Proposed · Open-source/open-weight AI: no material effect"));

        let legal = parse_oif_dataset(OifDataset::Legal, LEGAL);
        assert_eq!(legal.len(), 2);
        assert_eq!(legal[0].entry.title, "UMG v. DistroKid");
        assert_eq!(legal[0].entry.url, "https://legislationtracker.ai/legal?case=umg-recordings-v-distrokid-ddel-2026");
        assert!(legal[0].entry.summary.starts_with("US Litigation (federal court): D. Del. · Status: Pending · Open-source/open-weight AI: no material effect · Latest activity 2026-12-21."), "{}", legal[0].entry.summary);
        assert!(legal[1].entry.summary.contains("Open-source/open-weight AI: friction (an openly released model, dataset or code base is at issue)"));
        assert!(legal[1].activity.is_none());
    }

    #[test]
    fn oif_unexpected_shapes_degrade_gracefully() {
        assert!(parse_oif_dataset(OifDataset::Federal, "<html>not json</html>").is_empty());
        assert!(parse_oif_dataset(OifDataset::States, "{}").is_empty());
        assert!(parse_oif_dataset(OifDataset::Legal, "[1, \"x\", null]").is_empty());
        // Odd field types: numbers where strings are expected, latest as a string.
        let odd = r#"[{"key":"119-s1","title":42,"latest":"2026-01-01","os":"bad","status":"law"}]"#;
        let p = parse_oif_dataset(OifDataset::Federal, odd);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].entry.title, "119-s1");
        assert!(p[0].entry.summary.contains("Status: Became law"));
        assert!(p[0].activity.is_none());
        // Wrapper object tolerated.
        assert_eq!(parse_oif_dataset(OifDataset::Intl, r#"{"items":[{"id":"x","jur":"EU","title":"X"}]}"#).len(), 1);
    }

    #[test]
    fn oif_items_sort_by_most_recent_activity_desc_and_link_to_human_pages() {
        let merged = merge_oif_entries(all_entries());
        assert_eq!(merged.len(), 10);
        let urls: Vec<&str> = merged.iter().map(|e| e.url.as_str()).collect();
        assert_eq!(urls[0], "https://legislationtracker.ai/federal?bill=119-hr6207"); // 2026-12-22
        let dates: Vec<Option<DateTime<Utc>>> = merged.iter().map(|e| e.published).collect();
        for w in dates.windows(2) {
            assert!(w[0] >= w[1] || w[1].is_none(), "not newest first: {dates:?}");
        }
        assert!(dates.last().unwrap().is_none(), "undated litigation sorts last");
        // Same-day items from different datasets interleave by date, not by file.
        let top5: Vec<&str> = merged.iter().take(5).map(|e| e.url.as_str()).collect();
        assert!(top5.iter().any(|u| u.contains("/legal?case=")));
        assert!(top5.iter().any(|u| u.contains("/intl?j=cn")));
        let top6: Vec<&str> = merged.iter().take(6).map(|e| e.url.as_str()).collect();
        assert!(top6.iter().any(|u| u.contains("/states?bill=NJ")), "{top6:?}");
        for e in &merged {
            assert!(e.url.starts_with("https://legislationtracker.ai/"), "{}", e.url);
            assert!(!e.url.ends_with(".json") && !e.url.contains("/data/"), "{}", e.url);
            assert!(!is_machine_readable_url(&e.url), "{}", e.url);
            let mut item = crate::db::NewsItem {
                id: "x".into(), kind: "policy".into(), source: OIF_SOURCE_NAME.into(), title: e.title.clone(),
                url: e.url.clone(), summary: e.summary.clone(), published_ts: String::new(), is_breaking: false,
                read_at: None, fetched_ts: String::new(),
            };
            normalize_news_item(&mut item);
            assert_eq!(item.url, e.url, "normalization must keep OIF record pages");
        }
        let _ = find(&merged, "119-hr10768");
    }

    fn mock_with_oif() -> Arc<MockFeedFetcher> {
        let mock = Arc::new(MockFeedFetcher::new());
        mock.set(&OifDataset::Federal.data_url(), BILLS);
        mock.set(&OifDataset::States.data_url(), STATES);
        mock.set(&OifDataset::Intl.data_url(), INTL);
        mock.set(&OifDataset::Legal.data_url(), LEGAL);
        mock
    }

    #[test]
    fn oif_is_flagship_policy_starter_gated_by_policy_opt_in() {
        let feeds = starter_feeds();
        let policy: Vec<_> = feeds.iter().filter(|f| f.kind == NewsKind::Policy).collect();
        assert_eq!(policy[0].id, OIF_FEED_ID);
        assert_eq!(policy[0].name, OIF_SOURCE_NAME);
        assert_eq!(policy[0].url, "https://legislationtracker.ai/");
        let off = feeds_to_poll(&feeds, false);
        assert!(off.iter().all(|f| f.id != OIF_FEED_ID));
        let on = feeds_to_poll(&feeds, true);
        assert!(on.iter().any(|f| f.id == OIF_FEED_ID));
        // Existing configs that never mention OIF still get it once Policy is enabled.
        let cfg = crate::config::OmogConfig { news_policy_enabled: true, ..Default::default() };
        let resolved = resolve_feeds_for_config(&cfg);
        let oif = resolved.iter().find(|r| r.config.id == OIF_FEED_ID).unwrap();
        assert!(oif.active && oif.builtin);
        let cfg = crate::config::OmogConfig::default();
        assert!(!resolve_feeds_for_config(&cfg).iter().find(|r| r.config.id == OIF_FEED_ID).unwrap().active);
    }

    #[tokio::test]
    async fn oif_poller_fetches_four_files_only_when_opted_in_and_respects_browse_cap() {
        let db = Database::open_in_memory().unwrap();
        let mock = mock_with_oif();
        // A bigger federal file so the browse cap has something to trim.
        let mut big: Vec<serde_json::Value> = Vec::new();
        for i in 0..25 {
            big.push(serde_json::json!({"key": format!("119-hr{i}"), "cite": format!("H.R. {i}"), "title": format!("Bill {i}"),
                "latest": [format!("2026-11-{:02}", (i % 28) + 1), "x"], "status": "introduced", "statusLabel": "Introduced", "summary": "S", "rated": true, "os": {"score": 1}}));
        }
        mock.set(&OifDataset::Federal.data_url(), &serde_json::to_string(&big).unwrap());
        let poller = NewsPoller::with_starter_feeds(mock.clone() as Arc<dyn FeedFetcher>);

        poller.refresh(&db, false).await.unwrap();
        assert!(mock.requested_urls().iter().all(|u| !u.starts_with(OIF_SITE)), "OIF contacted while opted out");

        let report = poller.refresh(&db, true).await.unwrap();
        let oif = report.feeds.iter().find(|f| f.feed_id == OIF_FEED_ID).unwrap();
        assert_eq!(oif.status, "updated");
        assert_eq!(oif.items, 25 + 3 + 3 + 2);
        for d in OifDataset::ALL {
            assert!(mock.requested_urls().contains(&d.data_url()));
        }
        let browse = db.list_news(&NewsQuery { q: None, kinds: vec!["policy".into()], limit: 500, breaking_only: false, source: None }).unwrap();
        let oif_browse: Vec<_> = browse.iter().filter(|i| i.source == OIF_SOURCE_NAME).collect();
        assert_eq!(oif_browse.len(), NEWS_BROWSE_PER_SOURCE_CAP);
        assert_eq!(oif_browse[0].url, "https://legislationtracker.ai/legal?case=umg-recordings-v-distrokid-ddel-2026");
        for w in oif_browse.windows(2) {
            assert!(w[0].published_ts >= w[1].published_ts);
        }
        assert!(oif_browse.iter().all(|i| i.url.starts_with("https://legislationtracker.ai/") && !i.url.contains("/data/")));
        // Search reaches the full stored dataset beyond the 15-item browse cap.
        let all = db.list_news(&NewsQuery { q: Some("H.R.".into()), kinds: vec!["policy".into()], limit: 500, breaking_only: false, source: None }).unwrap();
        assert_eq!(all.iter().filter(|i| i.source == OIF_SOURCE_NAME).count(), 25);
    }

    #[tokio::test]
    async fn oif_one_failed_file_keeps_the_others_and_all_failed_is_an_error() {
        let db = Database::open_in_memory().unwrap();
        let mock = mock_with_oif();
        mock.bodies.lock().unwrap().remove(&OifDataset::States.data_url());
        let poller = NewsPoller::new(starter_feeds(), mock.clone() as Arc<dyn FeedFetcher>);
        let report = poller.refresh(&db, true).await.unwrap();
        let oif = report.feeds.iter().find(|f| f.feed_id == OIF_FEED_ID).unwrap();
        assert_eq!(oif.status, "updated");
        assert_eq!(oif.items, 7);
        assert!(oif.error.is_some());

        let empty = Arc::new(MockFeedFetcher::new());
        let poller = NewsPoller::new(starter_feeds(), empty as Arc<dyn FeedFetcher>);
        let report = poller.refresh(&db, true).await.unwrap();
        let oif = report.feeds.iter().find(|f| f.feed_id == OIF_FEED_ID).unwrap();
        assert_eq!(oif.status, "error");
    }
}
