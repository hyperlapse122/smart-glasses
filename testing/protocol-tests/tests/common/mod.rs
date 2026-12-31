// Some service helpers use the dependency's global schema, which accepts a file override.
pub fn require_bundled_schema() {
    assert!(
        std::env::var_os("ODD_EMULATOR_WIRE_SCHEMA").is_none(),
        "unset ODD_EMULATOR_WIRE_SCHEMA to use only the bundled independent schema"
    );
}
