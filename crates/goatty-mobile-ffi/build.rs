//! The terminal parser has C++ in it (simdutf). On Android its runtime isn't part of the system, so it's
//! linked in: `CXXSTDLIB=c++_static`, which Gradle's `buildRust` sets, needs this second half.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=c++abi");
    }
}
