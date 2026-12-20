use std::path::PathBuf;
use thiserror::Error;

/// Exit codes for the omog CLI (agent-native contract).
pub mod exit_code {
    pub const OK: i32 = 0;
    pub const ERROR: i32 = 1;
    pub const USAGE: i32 = 2;
    pub const VERIFY_FAILED: i32 = 3;
    pub const TERMS_GATED: i32 = 4;
}

#[derive(Debug, Error)]
pub enum OmogError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("TOML parse error: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("verification failed: {0}")]
    VerifyFailed(String),

    #[error("unsafe path {path}: {reason}")]
    UnsafePath { path: PathBuf, reason: String },

    #[error("terms-gated asset cannot be auto-approved or auto-accepted: {0}")]
    TermsGated(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("engine error: {0}")]
    Engine(String),

    #[error("adapter error: {0}")]
    Adapter(String),

    #[error("invalid argument: {0}")]
    InvalidArg(String),
}

impl OmogError {
    pub fn exit_code(&self) -> i32 {
        match self {
            OmogError::InvalidArg(_) => exit_code::USAGE,
            OmogError::VerifyFailed(_) | OmogError::UnsafePath { .. } => exit_code::VERIFY_FAILED,
            OmogError::TermsGated(_) => exit_code::TERMS_GATED,
            _ => exit_code::ERROR,
        }
    }
}

pub type Result<T> = std::result::Result<T, OmogError>;
