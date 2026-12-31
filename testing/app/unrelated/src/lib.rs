//! An independent UniFFI library with a type named `Capabilities`.

uniffi::setup_scaffolding!();

#[derive(uniffi::Record)]
pub struct Capabilities {
    pub text: String,
}

#[uniffi::export]
pub fn unrelated_capabilities() -> Capabilities {
    Capabilities {
        text: "unrelated crate says hello".into(),
    }
}
