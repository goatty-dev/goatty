//! The library the apps load: UniFFI's functions for everything that isn't
//! drawn, and a few hand-written ones for drawing, which UniFFI would copy
//! too often.

goatty_mobile_core::uniffi_reexport_scaffolding!();

#[cfg(not(target_vendor = "apple"))]
mod jvm;
