pub mod mock;
pub mod rqbit;

use crate::error::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type TorrentId = String;

/// Request to start seeding a local Library path.
#[derive(Debug, Clone)]
pub struct SeedLocalRequest {
    pub library_id: String,
    pub path: PathBuf,
    /// Generated .torrent bytes (already stamped when unvetted).
    pub torrent_bytes: Vec<u8>,
    pub unvetted: bool,
    /// Outgoing client identity string, e.g. "Omog 0.2.0 (unvetted)".
    pub client_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TransferSnapshot {
    pub id: TorrentId,
    pub name: String,
    pub state: String,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub finished: bool,
    pub paused: bool,
    pub output_dir: PathBuf,
    #[serde(default)]
    pub download_speed_bps: u64,
    #[serde(default)]
    pub upload_speed_bps: u64,
    #[serde(default)]
    pub peers: u32,
}

#[async_trait]
pub trait TorrentEngine: Send + Sync {
    async fn add_magnet(&self, magnet_uri: &str, output_dir: PathBuf) -> Result<TransferSnapshot>;
    async fn pause(&self, id: &str) -> Result<()>;
    async fn resume(&self, id: &str) -> Result<()>;
    async fn remove(&self, id: &str, delete_files: bool) -> Result<()>;
    async fn status(&self, id: &str) -> Result<TransferSnapshot>;
    async fn list_transfers(&self) -> Result<Vec<TransferSnapshot>>;
    /// Start seeding a local path from generated .torrent bytes.
    async fn seed_local(&self, req: SeedLocalRequest) -> Result<TransferSnapshot>;
    /// Stop the engine and release its network listeners (BitTorrent port, UPnP, DHT).
    /// Must return within a bounded time. Default: nothing to stop (e.g. MockEngine).
    async fn shutdown(&self) {}
}
