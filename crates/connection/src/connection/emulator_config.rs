use super::target::{BuildEmulatorOverride, ConnectionSelection, select_connection};

/// Select the startup target from the platform-supplied values of
/// `EVEN_EMULATOR_WS_URL` and `EVEN_EMULATOR_TOKEN` and the saved target.
/// Empty environment values count as unset. If either value is set, the
/// override takes precedence and incomplete or invalid inputs lock selection.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn select_connection_from_environment(
    url: Option<String>,
    token: Option<String>,
    persisted: Option<String>,
) -> ConnectionSelection {
    let url = url.filter(|value| !value.is_empty());
    let token = token.filter(|value| !value.is_empty());
    let build = if url.is_some() || token.is_some() {
        Some(BuildEmulatorOverride { url, token })
    } else {
        None
    };
    select_connection(build, persisted)
}
