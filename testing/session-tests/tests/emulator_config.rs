use even_sdk::connection::{
    ConnectionEmulatorSource, ConnectionTarget, encode_user_target,
    select_connection_from_environment,
};

const URL: &str = "ws://127.0.0.1:12345/";
const TOKEN: &str = "token-123";

#[test]
fn absent_or_empty_environment_leaves_the_default_and_saved_target_available() {
    let saved = ConnectionTarget::Emulator {
        url: "ws://localhost:47811/".into(),
        token: "ABCD2345".into(),
        label: "Local".into(),
        source: ConnectionEmulatorSource::Manual,
    };
    let persisted = encode_user_target(saved.clone()).expect("valid saved target");

    for (url, token) in [
        (None, None),
        (Some(""), None),
        (None, Some("")),
        (Some(""), Some("")),
    ] {
        let selection = select_connection_from_environment(
            url.map(str::to_owned),
            token.map(str::to_owned),
            None,
        );
        assert!(!selection.locked);
        assert!(matches!(selection.target, ConnectionTarget::Hardware));

        let selection = select_connection_from_environment(
            url.map(str::to_owned),
            token.map(str::to_owned),
            Some(persisted.clone()),
        );
        assert!(!selection.locked);
        assert!(selection.target == saved);
    }
}

#[test]
fn complete_environment_selects_the_build_target_with_its_credentials() {
    let selection = select_connection_from_environment(
        Some(URL.into()),
        Some(TOKEN.into()),
        encode_user_target(ConnectionTarget::Hardware),
    );
    assert!(selection.locked);
    assert!(matches!(
        selection.target,
        ConnectionTarget::Emulator { url, token, source: ConnectionEmulatorSource::Build, .. }
            if url == URL && token == TOKEN
    ));
}

#[test]
fn partial_or_invalid_environment_locks_to_a_visible_error() {
    let persisted = encode_user_target(ConnectionTarget::Hardware).expect("valid saved target");
    for (url, token, invalid_field) in [
        (Some(URL), None, "EVEN_EMULATOR_TOKEN is missing"),
        (Some(URL), Some(""), "EVEN_EMULATOR_TOKEN is missing"),
        (None, Some(TOKEN), "EVEN_EMULATOR_WS_URL is missing"),
        (Some(""), Some(TOKEN), "EVEN_EMULATOR_WS_URL is missing"),
        (
            Some("http://127.0.0.1:12345/"),
            Some(TOKEN),
            "EVEN_EMULATOR_WS_URL must be a valid",
        ),
        (
            Some("not a url"),
            Some(TOKEN),
            "EVEN_EMULATOR_WS_URL must be a valid",
        ),
        (
            Some(URL),
            Some("tok en"),
            "EVEN_EMULATOR_TOKEN must not contain whitespace",
        ),
        (Some(" "), None, "EVEN_EMULATOR_WS_URL is empty"),
        (None, Some(" "), "EVEN_EMULATOR_TOKEN is empty"),
    ] {
        let selection = select_connection_from_environment(
            url.map(str::to_owned),
            token.map(str::to_owned),
            Some(persisted.clone()),
        );
        assert!(selection.locked, "{invalid_field}");
        assert!(
            matches!(selection.target, ConnectionTarget::Invalid { message } if message.contains(invalid_field)),
            "{invalid_field}"
        );
    }
}
