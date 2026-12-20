use crate::adapters::starter_catalog::{ToolReleaseRule, per_tool_release_rules};
use crate::error::{OmogError, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Deserialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolReleaseUpdate {
    pub slug: String,
    pub repo: String,
    pub latest_tag: String,
    pub published_at: Option<String>,
    pub etag: Option<String>,
    pub not_modified: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct AurRpcResponse {
    #[serde(default)]
    results: Vec<AurRpcResult>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AurRpcResult {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "Version")]
    pub version: String,
    #[serde(rename = "OutOfDate")]
    pub out_of_date: Option<i64>,
}

pub fn select_matching_release<'a>(
    releases: &'a [GhRelease],
    rule: &ToolReleaseRule,
) -> Option<&'a GhRelease> {
    releases.iter().find(|r| {
        if r.draft {
            return false;
        }
        if rule
            .ignore_tag_prefixes
            .iter()
            .any(|pfx| r.tag_name.starts_with(pfx))
        {
            return false;
        }
        if rule.prerelease_only {
            return r.prerelease;
        }
        if !rule.include_prereleases && r.prerelease {
            return false;
        }
        true
    })
}

/// Read-only ETag-conditional GitHub Releases check for a curated tool.
pub async fn check_github_release(
    rule: &ToolReleaseRule,
    etag: Option<&str>,
) -> Result<Option<ToolReleaseUpdate>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("omog/0.2.0 (read-only-release-checker)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;

    let url = format!("https://api.github.com/repos/{}/releases?per_page=10", rule.repo);
    let mut req = client.get(&url);
    if let Some(tag) = etag {
        req = req.header("If-None-Match", tag);
    }
    let resp = req.send().await.map_err(|e| OmogError::Http(e.to_string()))?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(Some(ToolReleaseUpdate {
            slug: rule.slug.clone(),
            repo: rule.repo.clone(),
            latest_tag: String::new(),
            published_at: None,
            etag: etag.map(String::from),
            not_modified: true,
        }));
    }
    let resp = resp
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let releases: Vec<GhRelease> = resp
        .json()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;

    Ok(select_matching_release(&releases, rule).map(|r| ToolReleaseUpdate {
        slug: rule.slug.clone(),
        repo: rule.repo.clone(),
        latest_tag: r.tag_name.clone(),
        published_at: r.published_at.clone(),
        etag: new_etag,
        not_modified: false,
    }))
}

/// Read-only AUR RPC v5 check (never installs packages; status badges only).
pub async fn check_aur_packages(pkg_names: &[&str]) -> Result<Vec<AurRpcResult>> {
    if pkg_names.is_empty() {
        return Ok(vec![]);
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("omog/0.2.0 (read-only-aur-check)")
        .build()
        .map_err(|e| OmogError::Http(e.to_string()))?;
    let query: String = pkg_names
        .iter()
        .map(|p| format!("arg[]={p}"))
        .collect::<Vec<_>>()
        .join("&");
    let url = format!("https://aur.archlinux.org/rpc/v5/info?{query}");
    let resp: AurRpcResponse = client
        .get(&url)
        .send()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?
        .error_for_status()
        .map_err(|e| OmogError::Http(e.to_string()))?
        .json()
        .await
        .map_err(|e| OmogError::Http(e.to_string()))?;
    Ok(resp.results)
}

pub fn default_tool_rules() -> Vec<ToolReleaseRule> {
    per_tool_release_rules()
}
