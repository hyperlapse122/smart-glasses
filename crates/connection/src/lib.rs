//! Connection selection, discovery, bridge probing, and GATT message validation.

pub mod connection;

pub use connection::*;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
