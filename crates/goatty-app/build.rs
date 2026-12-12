//! Windows: the goatty icon and version info in `goatty.exe` (Explorer,
//! Task Manager, the taskbar; GPUI loads the window icon from resource ID 1).
//! Does nothing for other targets.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/windows/goatty.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../packaging/windows/goatty.ico")
        .set("CompanyName", "goatty")
        .set("ProductName", "goatty")
        .set("FileDescription", "goatty")
        .set("OriginalFilename", "goatty.exe")
        .set("InternalName", "goatty")
        .set("LegalCopyright", "MIT OR Apache-2.0");
    if let Err(e) = res.compile_for("goatty") {
        panic!("couldn't embed the Windows resources (icon, version info): {e}");
    }
    // Delay-load heavy GUI, DirectX, WinRT, and ICU DLLs on MSVC builds so
    // short-lived handoff (`goatty` / `goatty --new`) and CLI invocations skip
    // loading 14+ DLLs before `main()` runs, while cold GUI launches load
    // `d3d11.dll`/`dxgi.dll` in parallel on the DirectX prewarm thread.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-lib=delayimp");
        for dll in [
            "d3d11.dll",
            "dxgi.dll",
            "dcomp.dll",
            "dwrite.dll",
            "dwmapi.dll",
            "uiautomationcore.dll",
            "icuuc.dll",
            "comctl32.dll",
            "imm32.dll",
            "winmm.dll",
            "ole32.dll",
            "oleaut32.dll",
            "shell32.dll",
            "shlwapi.dll",
        ] {
            println!("cargo:rustc-link-arg-bin=goatty=/DELAYLOAD:{dll}");
        }
    }
}
