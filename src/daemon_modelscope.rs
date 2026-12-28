use super::*;
use crate::adapters::modelscope;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

async fn wait_active(st: &AppState, id: &str) -> Result<()> {
    loop {
        let tr = st.db.get_transfer(id)?;
        match tr.stage.as_str() {
            "paused" => tokio::time::sleep(std::time::Duration::from_millis(300)).await,
            "downloading" => return Ok(()),
            other => return Err(OmogError::Engine(format!("transfer stopped ({other})"))),
        }
    }
}

async fn download(
    st: &AppState,
    tr: &crate::db::TransferRecord,
    staging: &std::path::Path,
    kind: &str,
    repo: &str,
) -> Result<u64> {
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .read_timeout(std::time::Duration::from_secs(60))
        .user_agent(concat!("Omog/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| OmogError::Engine(e.to_string()))?;
    let files = modelscope::list_files(&client, modelscope::MODELSCOPE_BASE, kind, repo).await?;
    if files.is_empty() {
        return Err(OmogError::Engine("ModelScope repository contains no downloadable files".into()));
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut downloaded = 0u64;
    let mut last = std::time::Instant::now();
    for f in files {
        wait_active(st, &tr.id).await?;
        let dest = staging.join(&f.path);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let url = modelscope::file_url(modelscope::MODELSCOPE_BASE, kind, repo, &f.path);
        let mut resp = client
            .get(&url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| OmogError::Engine(format!("ModelScope download {}: {e}", f.path)))?;
        let mut file = tokio::fs::File::create(&dest).await?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        while let Some(chunk) = resp.chunk().await.map_err(|e| OmogError::Engine(e.to_string()))? {
            file.write_all(&chunk).await?;
            hasher.update(&chunk);
            size += chunk.len() as u64;
            downloaded += chunk.len() as u64;
            if last.elapsed() >= std::time::Duration::from_millis(500) {
                wait_active(st, &tr.id).await?;
                let mut upd = st.db.get_transfer(&tr.id)?;
                upd.progress_bytes = downloaded;
                upd.total_bytes = total.max(downloaded);
                upd.updated_ts = chrono::Utc::now().to_rfc3339();
                st.db.upsert_transfer(&upd)?;
                last = std::time::Instant::now();
            }
        }
        file.flush().await?;
        if size != f.size {
            return Err(OmogError::VerifyFailed(format!(
                "ModelScope file {} has {size} bytes; expected {}",
                f.path, f.size
            )));
        }
        if let Some(expected) = f.sha256 {
            let actual = hex::encode(hasher.finalize());
            if actual != expected {
                return Err(OmogError::VerifyFailed(format!("ModelScope SHA-256 mismatch for {}", f.path)));
            }
        }
    }
    wait_active(st, &tr.id).await?;
    Ok(downloaded)
}

pub(super) fn start(
    st: &AppState,
    item: &crate::db::CatalogItem,
    variant: &crate::db::VariantRecord,
    tid: String,
    staging: PathBuf,
    target_tier: &str,
    now: String,
) -> Result<crate::db::TransferRecord> {
    if item.vetting_status == "quarantined" {
        return Err(OmogError::InvalidArg("this item is quarantined".into()));
    }
    if variant.terms_gated && variant.terms_accepted_at.is_none() {
        return Err(OmogError::InvalidArg(
            "ModelScope requires accepting this repository's terms; open the ModelScope page first".into(),
        ));
    }
    let rest = variant
        .magnet_uri
        .strip_prefix("https://modelscope.cn/")
        .ok_or_else(|| OmogError::InvalidArg("invalid ModelScope URL".into()))?;
    let (section, encoded) = rest
        .split_once('/')
        .ok_or_else(|| OmogError::InvalidArg("invalid ModelScope URL".into()))?;
    let kind = if section == "datasets" { "dataset" } else { "model" }.to_string();
    let trust: serde_json::Value = serde_json::from_str(&variant.trust_json).unwrap_or_default();
    let repo = trust
        .get("repo_id")
        .and_then(|v| v.as_str())
        .unwrap_or(encoded)
        .to_string();
    if !crate::adapters::hub_common::valid_repo(&repo) {
        return Err(OmogError::InvalidArg("invalid ModelScope repository".into()));
    }
    std::fs::create_dir_all(&staging)?;
    let tr = crate::db::TransferRecord {
        id: tid.clone(),
        variant_id: variant.id.clone(),
        stage: "downloading".into(),
        target_tier: target_tier.into(),
        progress_bytes: 0,
        total_bytes: variant.size_bytes,
        uploaded_bytes_total: 0,
        ratio: 0.0,
        seed_rule_id: None,
        vetting_status: item.vetting_status.clone(),
        updated_ts: now,
        engine_id: Some(format!("http:{tid}")),
        staging_path: Some(staging.to_string_lossy().to_string()),
        download_speed_bps: 0,
        upload_speed_bps: 0,
        peers: 1,
        error_msg: None,
        quarantine_report: None,
    };
    st.db.upsert_transfer(&tr)?;
    let _ = st.events_tx.send(format!("transfer:started:{tid}"));
    let st_bg = st.clone();
    let tr_bg = tr.clone();
    tokio::spawn(async move {
        match download(&st_bg, &tr_bg, &staging, &kind, &repo).await {
            Ok(n) => {
                let mut done = tr_bg.clone();
                done.progress_bytes = n;
                done.total_bytes = n;
                if let Err(e) = promote_completed_transfer(&st_bg, &done).await {
                    fail(&st_bg, &tr_bg, e.to_string());
                }
            }
            Err(e) => fail(&st_bg, &tr_bg, e.to_string()),
        }
    });
    Ok(tr)
}

fn fail(st: &AppState, tr: &crate::db::TransferRecord, error: String) {
    if let Ok(mut failed) = st.db.get_transfer(&tr.id) {
        failed.stage = "error".into();
        failed.error_msg = Some(error);
        failed.updated_ts = chrono::Utc::now().to_rfc3339();
        let _ = st.db.upsert_transfer(&failed);
        let _ = st.events_tx.send(format!("transfer:failed:{}", tr.id));
    }
}
