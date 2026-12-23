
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

/// Mimir's live-verified Dec 25 beta starter feed pack (omog_news_feeds_v2, 28 feeds:
/// models 7, tools 8, datasets 5, policy_access 8). Embedded verbatim.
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
            let url = it
                .get("url")
                .or_else(|| it.get("external_url"))
                .or_else(|| it.get("id"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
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
            let cache = db.get_news_feed_cache(&feed.id)?;
            let req = FetchRequest {
                url: feed.url.clone(),
                etag: if feed.supports_etag { cache.as_ref().and_then(|c| c.0.clone()) } else { None },
                last_modified: if feed.supports_last_modified { cache.as_ref().and_then(|c| c.1.clone()) } else { None },
            };
            let kind = feed.kind.as_str();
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
                        let item = NewsItem {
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
                        db.upsert_news_item(&item)?;
                        n += 1;
                    }
                    db.set_news_feed_cache(&feed.id, etag.as_deref(), last_modified.as_deref())?;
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

#[cfg(test)]
mod entity_boundary_tests {
    #[test]
    fn decode_entities_handles_multibyte_chars_near_ampersand() {
        let out = super::decode_entities("Tom & “quoted” &amp; Jerry &");
        assert!(out.contains("“quoted”"));
        assert!(out.contains("& Jerry"));
    }
}
