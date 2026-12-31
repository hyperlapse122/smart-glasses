//! GoMore health parsing and local history for the Even Realities R1 ring.

mod crc;
mod numeric;
mod wire;

pub mod gomore;
pub mod health_history;
pub mod storage;

#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    #[error("{detail}")]
    InvalidState { detail: String },
    #[error("{detail}")]
    InvalidInput { detail: String },
    #[error("{detail}")]
    Protocol { detail: String },
}

pub type Result<T> = std::result::Result<T, SdkError>;
