//! The library the apps load: UniFFI's functions for everything that isn't
//! drawn, and a few hand-written ones for drawing, which UniFFI would copy
//! too often.

goatty_mobile_core::uniffi_reexport_scaffolding!();

#[cfg(not(target_vendor = "apple"))]
mod jvm;
// Also on Linux, where its tests run and Swift can be tried.
#[cfg(not(target_os = "android"))]
mod native;

/// RGBA as both platforms' pictures want it: colors multiplied by their alpha.
fn premultiply(from: &[u8], to: &mut [u8]) {
    for (to, from) in to.as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
        let [r, g, b, a] = *from;
        let mul = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
        *to = if a == 255 { *from } else { [mul(r), mul(g), mul(b), a] };
    }
}
