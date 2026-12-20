use crate::engine::{TorrentEngine, TransferSnapshot};
use crate::error::{OmogError, Result};
use async_trait::async_trait;
use librqbit::api::TorrentIdOrHash;
use librqbit::{
    AddTorrent, AddTorrentOptions, DhtSessionConfig, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};
use std::path::PathBuf;
use std::sync::Arc;

/// Concrete BitTorrent backend wrapping librqbit 9.1 (rustls, state strictly in state_dir).
pub struct RqbitEngine {
    session: Arc<Session>,
    default_output_dir: PathBuf,
}

impl RqbitEngine {
    pub async fn start(
        staging_dir: PathBuf,
        state_dir: PathBuf,
        bind_interface: Option<String>,
        enable_dht: bool,
    ) -> Result<Self> {
        std::fs::create_dir_all(&staging_dir)?;
        let persist_dir = state_dir.join("rqbit-session");
        std::fs::create_dir_all(&persist_dir)?;

        let dht = if enable_dht {
            Some(DhtSessionConfig {
                persistence: Some(librqbit::dht::DhtPersistenceConfig { config_filename: Some(state_dir.join("rqbit-dht.json")), ..Default::default() }),
                ..Default::default()
            })
        } else {
            None
        };

        let opts = SessionOptions {
            dht,
            bind_device_name: bind_interface,
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json {
                folder: Some(persist_dir),
            }),
            client_name_and_version: Some(format!("omog {}", env!("CARGO_PKG_VERSION"))),
            ..Default::default()
        };

        let session = Session::new_with_opts(staging_dir.clone(), opts)
            .await
            .map_err(|e| OmogError::Engine(format!("failed to start librqbit session: {e}")))?;

        Ok(Self {
            session,
            default_output_dir: staging_dir,
        })
    }

    fn snapshot_from_handle(&self, id: usize, handle: &Arc<ManagedTorrent>) -> TransferSnapshot {
        let stats = handle.stats();
        let state = match stats.state {
            TorrentStatsState::Initializing { paused } => if paused { "paused" } else { "verifying" },
            TorrentStatsState::Live => {
                if stats.finished {
                    "seeding"
                } else {
                    "downloading"
                }
            }
            TorrentStatsState::Paused => "paused",
            TorrentStatsState::Error => "error",
        };
        let paused = matches!(stats.state, TorrentStatsState::Paused | TorrentStatsState::Initializing { paused: true });
        let name = handle
            .name()
            .unwrap_or_else(|| format!("torrent-{id}"));
        TransferSnapshot {
            id: id.to_string(),
            name,
            state: state.to_string(),
            progress_bytes: stats.progress_bytes,
            total_bytes: stats.total_bytes,
            uploaded_bytes: stats.uploaded_bytes,
            finished: stats.finished,
            paused,
            output_dir: self.default_output_dir.clone(),
        }
    }

    fn parse_id(id: &str) -> Result<TorrentIdOrHash> {
        if let Ok(num) = id.parse::<usize>() {
            return Ok(TorrentIdOrHash::Id(num));
        }
        Err(OmogError::InvalidArg(format!("invalid librqbit torrent id '{id}'")))
    }
}

#[async_trait]
impl TorrentEngine for RqbitEngine {
    async fn add_magnet(&self, magnet_uri: &str, output_dir: PathBuf) -> Result<TransferSnapshot> {
        let opts = AddTorrentOptions {
            output_folder: Some(output_dir.to_string_lossy().to_string()),
            overwrite: false,
            ..Default::default()
        };
        let resp = self
            .session
            .add_torrent(AddTorrent::from_url(magnet_uri), Some(opts))
            .await
            .map_err(|e| OmogError::Engine(format!("add_magnet failed: {e}")))?;
        let handle = resp
            .into_handle()
            .ok_or_else(|| OmogError::Engine("torrent added in list-only mode".into()))?;
        let id = handle.id();
        Ok(self.snapshot_from_handle(id, &handle))
    }

    async fn pause(&self, id: &str) -> Result<()> {
        let tid = Self::parse_id(id)?;
        let handle = self
            .session
            .get(tid)
            .ok_or_else(|| OmogError::NotFound(format!("torrent '{id}'")))?;
        self.session
            .pause(&handle)
            .await
            .map_err(|e| OmogError::Engine(format!("pause failed: {e}")))
    }

    async fn resume(&self, id: &str) -> Result<()> {
        let tid = Self::parse_id(id)?;
        let handle = self
            .session
            .get(tid)
            .ok_or_else(|| OmogError::NotFound(format!("torrent '{id}'")))?;
        self.session
            .unpause(&handle)
            .await
            .map_err(|e| OmogError::Engine(format!("resume failed: {e}")))
    }

    async fn remove(&self, id: &str, delete_files: bool) -> Result<()> {
        let tid = Self::parse_id(id)?;
        self.session
            .delete(tid, delete_files)
            .await
            .map_err(|e| OmogError::Engine(format!("remove failed: {e}")))
    }

    async fn status(&self, id: &str) -> Result<TransferSnapshot> {
        let tid = Self::parse_id(id)?;
        let handle = self
            .session
            .get(tid)
            .ok_or_else(|| OmogError::NotFound(format!("torrent '{id}'")))?;
        Ok(self.snapshot_from_handle(handle.id(), &handle))
    }

    async fn list_transfers(&self) -> Result<Vec<TransferSnapshot>> {
        let items = self.session.with_torrents(|iter| {
            iter.map(|(id, h)| self.snapshot_from_handle(id, h))
                .collect::<Vec<_>>()
        });
        Ok(items)
    }
}
