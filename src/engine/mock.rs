use crate::engine::{SeedLocalRequest, TorrentEngine, TransferSnapshot};
use crate::error::{OmogError, Result};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use uuid::Uuid;

/// Offline deterministic engine for unit & integration tests (zero network, zero downloads).
#[derive(Default)]
pub struct MockEngine {
    inner: Mutex<BTreeMap<String, TransferSnapshot>>,
    seeds: Mutex<Vec<SeedLocalRequest>>,
}

impl MockEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Test helper: mark an in-flight mock transfer as downloaded/finished.
    pub fn complete_transfer(&self, id: &str, total_bytes: u64) -> Result<()> {
        let mut g = self.inner.lock().expect("mock engine lock");
        let item = g
            .get_mut(id)
            .ok_or_else(|| OmogError::NotFound(format!("transfer {id}")))?;
        item.progress_bytes = total_bytes;
        item.total_bytes = total_bytes;
        item.finished = true;
        item.paused = false;
        item.state = "seeding".into();
        item.download_speed_bps = 0;
        Ok(())
    }

    /// Test helper: update progress and live stats for an in-flight mock transfer.
    pub fn set_progress(
        &self,
        id: &str,
        progress_bytes: u64,
        total_bytes: u64,
        dl_bps: u64,
        ul_bps: u64,
        peers: u32,
    ) -> Result<()> {
        let mut g = self.inner.lock().expect("mock engine lock");
        let item = g
            .get_mut(id)
            .ok_or_else(|| OmogError::NotFound(format!("transfer {id}")))?;
        item.progress_bytes = progress_bytes;
        item.total_bytes = total_bytes;
        item.download_speed_bps = dl_bps;
        item.upload_speed_bps = ul_bps;
        item.peers = peers;
        Ok(())
    }

    /// Seed requests received so far (test inspection).
    pub fn seed_requests(&self) -> Vec<SeedLocalRequest> {
        self.seeds.lock().unwrap().clone()
    }
}

#[async_trait]
impl TorrentEngine for MockEngine {
    async fn add_magnet(&self, magnet_uri: &str, output_dir: PathBuf) -> Result<TransferSnapshot> {
        if !magnet_uri.starts_with("magnet:?") {
            return Err(OmogError::InvalidArg("expected magnet:? URI".into()));
        }
        let id = format!("mock-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let snap = TransferSnapshot {
            id: id.clone(),
            name: format!("mock-transfer-{id}"),
            state: "queued".into(),
            progress_bytes: 0,
            total_bytes: 1024 * 1024,
            uploaded_bytes: 0,
            finished: false,
            paused: false,
            output_dir,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            peers: 0,
        };
        self.inner.lock().unwrap().insert(id, snap.clone());
        Ok(snap)
    }

    async fn pause(&self, id: &str) -> Result<()> {
        let mut map = self.inner.lock().unwrap();
        let t = map
            .get_mut(id)
            .ok_or_else(|| OmogError::NotFound(format!("transfer '{id}'")))?;
        t.paused = true;
        t.state = "paused".into();
        Ok(())
    }

    async fn resume(&self, id: &str) -> Result<()> {
        let mut map = self.inner.lock().unwrap();
        let t = map
            .get_mut(id)
            .ok_or_else(|| OmogError::NotFound(format!("transfer '{id}'")))?;
        t.paused = false;
        t.state = "downloading".into();
        Ok(())
    }

    async fn remove(&self, id: &str, _delete_files: bool) -> Result<()> {
        let mut map = self.inner.lock().unwrap();
        map.remove(id)
            .ok_or_else(|| OmogError::NotFound(format!("transfer '{id}'")))?;
        Ok(())
    }

    async fn status(&self, id: &str) -> Result<TransferSnapshot> {
        self.inner
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| OmogError::NotFound(format!("transfer '{id}'")))
    }

    async fn list_transfers(&self) -> Result<Vec<TransferSnapshot>> {
        Ok(self.inner.lock().unwrap().values().cloned().collect())
    }

    async fn seed_local(&self, req: SeedLocalRequest) -> Result<TransferSnapshot> {
        // Offline: records the request, never opens sockets or touches the network.
        let id = format!("mock-seed-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let snap = TransferSnapshot {
            id: id.clone(),
            name: req
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| req.library_id.clone()),
            state: "seeding".into(),
            progress_bytes: 0,
            total_bytes: 0,
            uploaded_bytes: 0,
            finished: true,
            paused: false,
            download_speed_bps: 0,
            upload_speed_bps: 0,
            peers: 0,
            output_dir: req.path.clone(),
        };
        self.seeds.lock().unwrap().push(req);
        self.inner.lock().unwrap().insert(id, snap.clone());
        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_engine_lifecycle() {
        let eng = MockEngine::new();
        let t = eng
            .add_magnet("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567", PathBuf::from("/tmp/omog-test"))
            .await
            .unwrap();
        eng.pause(&t.id).await.unwrap();
        assert!(eng.status(&t.id).await.unwrap().paused);
        eng.resume(&t.id).await.unwrap();
        assert!(!eng.status(&t.id).await.unwrap().paused);
        assert_eq!(eng.list_transfers().await.unwrap().len(), 1);
        eng.remove(&t.id, false).await.unwrap();
        assert!(eng.list_transfers().await.unwrap().is_empty());
    }
}
