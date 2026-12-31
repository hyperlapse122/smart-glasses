//! Shared glasses interfaces and optional device drivers.
pub use smart_glasses_core::*;
#[cfg(feature = "even")]
pub use smart_glasses_even as even;

#[cfg(feature = "uniffi")]
#[doc(hidden)]
pub use smart_glasses_core::uniffi_reexport_scaffolding as __core;
#[cfg(all(feature = "even", feature = "uniffi"))]
#[doc(hidden)]
pub use smart_glasses_even::session::uniffi_reexport_scaffolding as __even;
#[cfg(all(not(feature = "even"), feature = "uniffi"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __even {
    () => {};
}

/// Export the enabled bindings from the application's library.
#[cfg(feature = "uniffi")]
#[macro_export]
macro_rules! export_bindings {
    () => {
        $crate::__core!();
        $crate::__even!();
    };
}
