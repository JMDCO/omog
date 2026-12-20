pub mod mock;
pub mod rqbit;

use crate::error::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type TorrentId = String;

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
}

#[async_trait]
pub trait TorrentEngine: Send + Sync {
    async fn add_magnet(&self, magnet_uri: &str, output_dir: PathBuf) -> Result<TransferSnapshot>;
    async fn pause(&self, id: &str) -> Result<()>;
    async fn resume(&self, id: &str) -> Result<()>;
    async fn remove(&self, id: &str, delete_files: bool) -> Result<()>;
    async fn status(&self, id: &str) -> Result<TransferSnapshot>;
    async fn list_transfers(&self) -> Result<Vec<TransferSnapshot>>;
}
