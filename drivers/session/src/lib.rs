//! Device-specific host utilities. No platform BLE implementation is linked here.
pub mod efs_transfer;
pub mod mock;

uniffi::setup_scaffolding!();

pub mod connection;
pub mod gomore;
pub mod storage;
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SdkError {
    #[error("session is closed")]
    Closed,
    #[error("{detail}")]
    InvalidState { detail: String },
    #[error("{detail}")]
    InvalidInput { detail: String },
    #[error("{detail}")]
    Protocol { detail: String },
    #[error("unsupported action: {action}")]
    UnsupportedAction { action: String },
    #[error("g2_magic_exhausted: all request IDs are in use")]
    G2MagicExhausted { retryable: bool },
}
type Result<T> = std::result::Result<T, SdkError>;

mod lc3;
mod redaction;
pub use redaction::{redact_firmware_text, redact_text, redact_url_for_display};
