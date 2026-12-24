use crate::engine::{SeedLocalRequest, TorrentEngine, TransferSnapshot};
use crate::error::{OmogError, Result};
use async_trait::async_trait;
use librqbit::api::TorrentIdOrHash;
use librqbit::{
    AddTorrent, AddTorrentOptions, DhtSessionConfig, ListenerMode, ListenerOptions, ManagedTorrent,
    Session, SessionOptions, TorrentStatsState,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

/// Upper bound for librqbit session shutdown (Session::stop() itself waits ~1s).
const ENGINE_STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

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
        vetting_enabled: bool,
        bt_listen_port: u16,
        bt_upnp_enabled: bool,
    ) -> Result<Self> {
        std::fs::create_dir_all(&staging_dir)?;
        std::fs::create_dir_all(&state_dir)?;

        let dht = if enable_dht {
            Some(DhtSessionConfig {
                persistence: Some(librqbit::dht::DhtPersistenceConfig { config_filename: Some(state_dir.join("rqbit-dht.json")), ..Default::default() }),
                ..Default::default()
            })
        } else {
            None
        };

        let listen = Some(ListenerOptions {
            mode: ListenerMode::TcpOnly,
            listen_addr: SocketAddr::from(([0, 0, 0, 0], bt_listen_port)),
            enable_upnp_port_forwarding: bt_upnp_enabled,
            ..Default::default()
        });

        // Safety invariant: persistence is intentionally None so librqbit NEVER auto-starts
        // downloads or auto-seeds remembered torrents on daemon startup.
        let opts = SessionOptions {
            dht,
            listen,
            bind_device_name: bind_interface,
            fastresume: false,
            persistence: None,
            client_name_and_version: Some(crate::vetting::session_client_identity(vetting_enabled)),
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
        let (download_speed_bps, upload_speed_bps, peers) = match &stats.live {
            Some(live) => (
                live.download_speed.as_bytes(),
                live.upload_speed.as_bytes(),
                live.snapshot.peer_stats.live,
            ),
            None => (0, 0, 0),
        };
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
            download_speed_bps,
            upload_speed_bps,
            peers,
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

    async fn shutdown(&self) {
        // librqbit 9.1 Session::stop() pauses all torrents, cancels the session
        // CancellationToken (which drops the TCP listener task, the UPnP forwarder and
        // the DHT tasks spawned via spawn_with_cancel), then sleeps a fixed 1s.
        // Bound the whole thing so daemon shutdown can never hang on the engine.
        match tokio::time::timeout(ENGINE_STOP_TIMEOUT, self.session.stop()).await {
            Ok(()) => tracing::info!("RqbitEngine stopped (librqbit session cancelled)"),
            Err(_) => {
                self.session.cancellation_token().cancel();
                tracing::warn!(
                    "RqbitEngine stop timed out after {:?}; session cancelled directly",
                    ENGINE_STOP_TIMEOUT
                );
            }
        }
    }

    async fn seed_local(&self, req: SeedLocalRequest) -> Result<TransferSnapshot> {
        // librqbit 9.1 API surface for the outgoing identity (verified against the crate source):
        //   * SessionOptions::client_name_and_version: Option<String>  -> BEP 10 extended handshake "v"
        //     (peer_connection.rs: my_extended.v = handler.client_name_and_version()) and HTTP tracker User-Agent.
        //   * SessionOptions::peer_id: Option<Id20>                    -> BitTorrent peer id.
        // Both are SESSION-scoped, not per-torrent, and there is no public per-torrent override.
        // The session identity is therefore chosen at startup from cfg.vetting_enabled via
        // crate::vetting::session_client_identity(). req.client_name records the intended per-item
        // identity ("Omog <ver> (unvetted)") which is also stamped into the .torrent metadata.
        let _ = &req.client_name;
        let output_folder = if req.path.is_dir() {
            // librqbit::create_torrent strips path from multi-file entries and maps them
            // directly under output_folder. Passing req.path verifies in-place without
            // ever writing files into req.path.parent().
            req.path.clone()
        } else {
            // Single-file torrents store the basename in info.name, so the parent dir maps in-place.
            req.path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.default_output_dir.clone())
        };
        let opts = AddTorrentOptions {
            output_folder: Some(output_folder.to_string_lossy().to_string()),
            overwrite: true,
            ..Default::default()
        };
        let resp = self
            .session
            .add_torrent(AddTorrent::TorrentFileBytes(req.torrent_bytes.into()), Some(opts))
            .await
            .map_err(|e| OmogError::Engine(format!("seed_local failed: {e}")))?;
        let handle = resp
            .into_handle()
            .ok_or_else(|| OmogError::Engine("torrent added in list-only mode".into()))?;
        let id = handle.id();
        Ok(self.snapshot_from_handle(id, &handle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn seed_local_directory_verifies_in_place_without_writing_to_parent() {
        let tmp = tempdir().unwrap();
        let parent = tmp.path().join("archive");
        let model_dir = parent.join("demo-model");
        let sub_dir = model_dir.join("sub");
        std::fs::create_dir_all(&sub_dir).unwrap();
        let mut gguf = Vec::from(&b"GGUF"[..]);
        gguf.extend_from_slice(&3u32.to_le_bytes());
        gguf.extend_from_slice(b"demo-payload");
        std::fs::write(model_dir.join("weights.gguf"), &gguf).unwrap();
        std::fs::write(sub_dir.join("config.json"), r#"{"arch":"demo"}"#).unwrap();

        let (torrent_bytes, _magnet) = crate::vetting::generate_torrent(&model_dir, &[])
            .await
            .expect("generate_torrent");

        let staging = tmp.path().join("staging");
        let state = tmp.path().join("state");
        let engine = RqbitEngine::start(staging, state, None, false, true, 0, false)
            .await
            .expect("start RqbitEngine");

        let snap = engine
            .seed_local(SeedLocalRequest {
                library_id: "local:demo-model".into(),
                path: model_dir.clone(),
                torrent_bytes,
                unvetted: false,
                client_name: "Omog 0.2.0".into(),
            })
            .await
            .expect("seed_local");

        // Give librqbit a brief window to initialize/verify pieces in-place.
        for _ in 0..20 {
            if let Ok(cur) = engine.status(&snap.id).await
                && cur.finished
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let parent_entries: Vec<String> = std::fs::read_dir(&parent)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            parent_entries,
            vec!["demo-model".to_string()],
            "seed_local must never create or write files into req.path.parent(); found {parent_entries:?}"
        );
        assert!(model_dir.join("weights.gguf").is_file());
        assert!(sub_dir.join("config.json").is_file());

        engine.shutdown().await;
    }
}
