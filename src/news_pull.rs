//! News Article "Pull": resolve a news story to a local catalog item and queue it,
//! or hand off to Search with a useful query. Never dead-ends.
//! GET /v1/news/{id}/pull previews the same resolution without queueing anything.

use crate::db::{AgentQueueItem, CatalogItem, Database, NewsItem};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct NewsPullResult {
    /// "queued" | "already_queued" | "terms_locked" | "search"
    /// Preview-only (GET): "pullable" | "already_queued" | "terms_locked" | "unpullable" | "policy"
    pub action: String,
    pub news_id: String,
    pub query: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<AgentQueueItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "from", "new", "release", "released", "releases", "introducing", "announcing",
    "update", "now", "available", "open", "source", "model", "models", "tool", "tools", "dataset", "datasets",
    "how", "why", "what", "this", "that", "are", "you", "your", "our", "its", "into", "via", "using", "about",
    "version", "launch", "launches", "launched", "blog", "news", "here", "more", "than", "can", "has", "have",
];

fn is_repo_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// Extracts candidate "org/name" repository references from free text / URLs.
pub fn extract_repo_refs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if *c != '/' || i == 0 || i + 1 >= chars.len() {
            continue;
        }
        let mut s = i;
        while s > 0 && is_repo_char(chars[s - 1]) {
            s -= 1;
        }
        let mut e = i + 1;
        while e < chars.len() && is_repo_char(chars[e]) {
            e += 1;
        }
        if s == i || e == i + 1 {
            continue;
        }
        let org: String = chars[s..i].iter().collect();
        let mut name: String = chars[i + 1..e].iter().collect();
        while name.ends_with('.') {
            name.pop();
        }
        if let Some(stripped) = name.strip_suffix(".git") {
            name = stripped.to_string();
        }
        let org_l = org.to_ascii_lowercase();
        if ["http:", "https:", "www", "blob", "tree", "releases", "tag"].contains(&org_l.as_str()) || name.is_empty() {
            continue;
        }
        // Skip URL host fragments like "github.com/org" handled by next slash; skip hosts.
        if org_l.ends_with(".com") || org_l.ends_with(".co") || org_l.ends_with(".org") || org_l.ends_with(".io") || org_l.ends_with(".ai") || org_l.ends_with(".hf") {
            continue;
        }
        let r = format!("{org}/{name}");
        if !out.iter().any(|x: &String| x.eq_ignore_ascii_case(&r)) {
            out.push(r);
        }
    }
    out
}

fn norm(s: &str) -> String {
    s.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn contains_phrase(hay_norm: &str, needle: &str) -> bool {
    let n = norm(needle);
    if n.len() < 4 {
        return false;
    }
    format!(" {hay_norm} ").contains(&format!(" {n} "))
}

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '.' || c == '_'))
        .map(|t| t.trim_matches(|c: char| c == '.' || c == '-'))
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Picks a useful Search query from a story when no catalog match exists.
pub fn suggest_query(item: &NewsItem) -> String {
    let refs = extract_repo_refs(&format!("{} {} {}", item.url, item.title, item.summary));
    if let Some(r) = refs.first() {
        return r.split('/').nth(1).unwrap_or(r).to_string();
    }
    let toks = tokens(&item.title);
    // Prefer model-like tokens containing digits (Qwen3, Llama-4, FLUX.2 ...).
    if let Some(t) = toks.iter().find(|t| t.chars().any(|c| c.is_ascii_digit()) && t.chars().any(|c| c.is_alphabetic()) && t.len() >= 3) {
        return t.clone();
    }
    if let Some(t) = toks.iter().find(|t| {
        let l = t.to_ascii_lowercase();
        t.len() >= 3 && !STOP.contains(&l.as_str()) && t.chars().next().map(|c| c.is_uppercase()).unwrap_or(false)
    }) {
        return t.clone();
    }
    toks.iter()
        .find(|t| t.len() >= 4 && !STOP.contains(&t.to_ascii_lowercase().as_str()))
        .cloned()
        .unwrap_or_else(|| item.title.trim().to_string())
}

/// Finds the best catalog match for a news story.
pub fn match_catalog(db: &Database, item: &NewsItem) -> Option<(CatalogItem, &'static str)> {
    let all = db.list_catalog_filtered(None, None, Some("all")).ok()?;
    let text = format!("{} {} {}", item.title, item.summary, item.url);
    let refs = extract_repo_refs(&text);
    for r in &refs {
        if let Some(it) = all.iter().find(|it| it.repo_id.eq_ignore_ascii_case(r)) {
            return Some((it.clone(), "repo"));
        }
    }
    let url = item.url.trim().trim_end_matches('/');
    if !url.is_empty()
        && let Some(it) = all.iter().find(|it| !it.repo_id.is_empty() && url.to_ascii_lowercase().contains(&it.repo_id.to_ascii_lowercase()))
    {
        return Some((it.clone(), "url"));
    }
    let title_norm = norm(&item.title);
    let mut best: Option<(CatalogItem, usize)> = None;
    for it in &all {
        let name_hit = contains_phrase(&title_norm, &it.name) || contains_phrase(&title_norm, &it.slug.replace('-', " "));
        if name_hit {
            let len = norm(&it.name).len();
            if best.as_ref().map(|(_, l)| len > *l).unwrap_or(true) {
                best = Some((it.clone(), len));
            }
        }
    }
    best.map(|(it, _)| (it, "name"))
}

/// Resolves a news article against the local catalog. With commit = false nothing is
/// queued: a match that could be queued is reported as "pullable" instead.
fn resolve_news_pull(db: &Database, news_id: &str, rig_vram_gb: f32, commit: bool) -> Result<NewsPullResult, crate::error::OmogError> {
    let item = db.get_news_item(news_id)?;
    let query = suggest_query(&item);
    let search_handoff = |q: String, why: &str| NewsPullResult {
        action: if commit { "search".into() } else { "unpullable".into() },
        news_id: item.id.clone(),
        message: if commit {
            format!("Searching catalog for '{q}'… ({why})")
        } else {
            format!("No pullable catalog item is linked to this story ({why})")
        },
        query: q,
        item_id: None,
        item_type: None,
        matched_by: None,
        queue: None,
        source_url: Some(item.url.clone()),
    };

    // Policy stories are general/non-downloadable (spec §9.2): never pullable.
    if item.kind.eq_ignore_ascii_case("policy") {
        let mut r = search_handoff(query, "policy stories are not pullable");
        if !commit {
            r.action = "policy".into();
        }
        return Ok(r);
    }

    let Some((cat, how)) = match_catalog(db, &item) else {
        return Ok(search_handoff(query, "no catalog match yet"));
    };
    if cat.vetting_status == "quarantined" {
        let mut r = search_handoff(cat.name.clone(), "matched item is quarantined and cannot be pulled");
        r.item_id = Some(cat.id.clone());
        return Ok(r);
    }
    let view = db.inspect_item(&cat.id)?;
    // Prefer the smallest variant that is not terms-locked; fall back to the first one.
    let variant = view
        .variants
        .iter()
        .find(|v| !(v.terms_gated && v.terms_accepted_at.is_none()))
        .or_else(|| view.variants.first());
    let Some(variant) = variant else {
        return Ok(search_handoff(cat.name.clone(), "matched item has no pullable variant yet"));
    };
    let label = if cat.repo_id.is_empty() { cat.name.clone() } else { cat.repo_id.clone() };

    if variant.terms_gated && variant.terms_accepted_at.is_none() {
        return Ok(NewsPullResult {
            action: "terms_locked".into(),
            news_id: item.id.clone(),
            query: cat.name.clone(),
            message: format!("{label} is terms-gated · accept terms on the source site first (opened Inspect)"),
            item_id: Some(cat.id.clone()),
            item_type: Some(cat.item_type.clone()),
            matched_by: Some(how.into()),
            queue: None,
            source_url: Some(variant.magnet_uri.clone()).filter(|u| u.starts_with("http")),
        });
    }

    if let Some(existing) = db.list_queue()?.into_iter().find(|q| q.variant_id == variant.id && q.status == "pending") {
        return Ok(NewsPullResult {
            action: "already_queued".into(),
            news_id: item.id.clone(),
            query: cat.name.clone(),
            message: format!("{label} is already in the Agent Queue ({})", existing.req_id),
            item_id: Some(cat.id.clone()),
            item_type: Some(cat.item_type.clone()),
            matched_by: Some(how.into()),
            queue: Some(existing),
            source_url: None,
        });
    }

    if !commit {
        return Ok(NewsPullResult {
            action: "pullable".into(),
            news_id: item.id.clone(),
            query: cat.name.clone(),
            message: format!("Pull queues {label} for approval in the Agent Queue"),
            item_id: Some(cat.id.clone()),
            item_type: Some(cat.item_type.clone()),
            matched_by: Some(how.into()),
            queue: None,
            source_url: None,
        });
    }

    let reason = format!("Pulled from News: {}", item.title);
    let queued = db.stage_queue_request("news-pull", &variant.id, &reason, rig_vram_gb, false)?;
    Ok(NewsPullResult {
        action: "queued".into(),
        news_id: item.id.clone(),
        query: cat.name.clone(),
        message: format!("Queued {label} for approval in the Agent Queue ({})", queued.req_id),
        item_id: Some(cat.id.clone()),
        item_type: Some(cat.item_type.clone()),
        matched_by: Some(how.into()),
        queue: Some(queued),
        source_url: None,
    })
}

/// Resolves and (when possible) queues a pull for a news article.
pub fn pull_from_news(db: &Database, news_id: &str, rig_vram_gb: f32) -> Result<NewsPullResult, crate::error::OmogError> {
    resolve_news_pull(db, news_id, rig_vram_gb, true)
}

/// Read-only preview of what Pull would do for a news article (never queues).
pub fn preview_pull_from_news(db: &Database, news_id: &str, rig_vram_gb: f32) -> Result<NewsPullResult, crate::error::OmogError> {
    resolve_news_pull(db, news_id, rig_vram_gb, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::seed_offline_catalog;

    fn news(id: &str, title: &str, summary: &str, url: &str) -> NewsItem {
        NewsItem {
            id: id.into(),
            kind: "models".into(),
            source: "test".into(),
            title: title.into(),
            url: url.into(),
            summary: summary.into(),
            published_ts: "2026-12-21T00:00:00Z".into(),
            is_breaking: false,
            read_at: None,
            fetched_ts: "2026-12-21T00:00:00Z".into(),
        }
    }

    #[test]
    fn extracts_repo_refs_from_urls_and_text() {
        let refs = extract_repo_refs("See https://github.com/ggml-org/llama.cpp/releases and unsloth/Qwen3-32B-GGUF.");
        assert!(refs.iter().any(|r| r == "ggml-org/llama.cpp"), "{refs:?}");
        assert!(refs.iter().any(|r| r == "unsloth/Qwen3-32B-GGUF"), "{refs:?}");
    }

    #[test]
    fn direct_repo_match_queues_and_unknown_story_hands_off_to_search() {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        db.upsert_news_item(&news("n1", "llama.cpp adds new backend", "Release notes", "https://github.com/ggml-org/llama.cpp/releases/tag/b1")).unwrap();
        let r = pull_from_news(&db, "n1", 110.0).unwrap();
        assert_eq!(r.action, "queued", "{r:?}");
        assert!(r.queue.is_some());
        let again = pull_from_news(&db, "n1", 110.0).unwrap();
        assert_eq!(again.action, "already_queued");

        db.upsert_news_item(&news("n2", "Totally Unrelated Policy Hearing Scheduled", "Nothing here", "https://example.com/story")).unwrap();
        let r2 = pull_from_news(&db, "n2", 110.0).unwrap();
        assert_eq!(r2.action, "search");
        assert!(!r2.query.is_empty());
        assert!(r2.message.starts_with("Searching catalog for"));
    }

    #[test]
    fn terms_gated_match_is_locked_not_queued() {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        let gated = db
            .list_catalog_filtered(None, None, Some("all"))
            .unwrap()
            .into_iter()
            .find(|it| db.inspect_item(&it.id).map(|v| v.variants.iter().any(|x| x.terms_gated)).unwrap_or(false));
        let Some(g) = gated else { return };
        db.upsert_news_item(&news("n3", "Gated release", "", &format!("https://huggingface.co/{}", g.repo_id))).unwrap();
        let r = pull_from_news(&db, "n3", 110.0).unwrap();
        assert_eq!(r.action, "terms_locked", "{r:?}");
        assert!(db.list_queue().unwrap().is_empty());
    }

    #[test]
    fn preview_reports_pullable_without_queueing_and_flags_unpullable() {
        let db = Database::open_in_memory().unwrap();
        seed_offline_catalog(&db).unwrap();
        db.upsert_news_item(&news("p1", "llama.cpp adds new backend", "Release notes", "https://github.com/ggml-org/llama.cpp/releases/tag/b1")).unwrap();
        let p = preview_pull_from_news(&db, "p1", 110.0).unwrap();
        assert_eq!(p.action, "pullable", "{p:?}");
        assert_eq!(p.item_id.as_deref(), Some("tool:llama-cpp@b13549"));
        assert!(db.list_queue().unwrap().is_empty(), "preview must not queue");

        let r = pull_from_news(&db, "p1", 110.0).unwrap();
        assert_eq!(r.action, "queued");
        let p2 = preview_pull_from_news(&db, "p1", 110.0).unwrap();
        assert_eq!(p2.action, "already_queued");

        db.upsert_news_item(&news("p2", "Totally Unrelated Hearing Scheduled", "Nothing here", "https://example.com/story")).unwrap();
        let u = preview_pull_from_news(&db, "p2", 110.0).unwrap();
        assert_eq!(u.action, "unpullable", "{u:?}");
        assert!(u.item_id.is_none());

        let mut pol = news("p3", "llama.cpp policy hearing", "", "https://example.com/policy");
        pol.kind = "policy".into();
        db.upsert_news_item(&pol).unwrap();
        assert_eq!(preview_pull_from_news(&db, "p3", 110.0).unwrap().action, "policy");
        assert_eq!(pull_from_news(&db, "p3", 110.0).unwrap().action, "search");
        assert_eq!(db.list_queue().unwrap().len(), 1);
    }
}
