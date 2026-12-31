//! Connection selection, discovery state, and probe effects for native clients.

mod discovery;
mod emulator_config;
mod probe;
mod target;

pub use discovery::*;
pub use emulator_config::select_connection_from_environment;
pub use probe::*;
pub use target::*;

/// Validate before forwarding bridge input to a transport. A well-formed
/// message still needs a matching local request or active connection.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn is_valid_gatt_server_message(text: String) -> bool {
    serde_json::from_str(&text)
        .is_ok_and(|message| even_protocol::gatt::bridge::valid_server_message(&message))
}
