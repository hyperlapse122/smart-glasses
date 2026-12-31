//! Device-specific host utilities. No platform BLE implementation is linked here.
pub mod efs_transfer;
pub mod mock;

uniffi::setup_scaffolding!();
