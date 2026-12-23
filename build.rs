// Build script:
// * compiles the small C shim that implements the variadic functions of the
//   OpenFX host API (parameter get/set and messages), which stable Rust
//   cannot define itself;
// * on Windows, embeds the application icon and version information in the
//   .exe (shown by Explorer, the taskbar and "Open with");
// * stops builds for Intel Macs, which are no longer supported (Homebrew,
//   which provides FFmpeg there, stopped publishing prebuilt Intel macOS
//   packages in August 2026). Apple silicon Macs are supported.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        panic!("Motionsmith no longer supports Intel Macs (Homebrew stopped publishing prebuilt Intel macOS packages in August 2026). Build on, or for, Apple silicon: --target aarch64-apple-darwin");
    }
    println!("cargo:rerun-if-changed=src/ofx/shim.c");
    cc::Build::new().file("src/ofx/shim.c").warnings(true).compile("ms_ofx_shim");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/motionsmith.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/motionsmith.ico")
            .set("ProductName", "Motionsmith")
            .set("FileDescription", "Motionsmith video editor")
            .set("OriginalFilename", "motionsmith.exe");
        if let Err(e) = res.compile() {
            // a missing resource compiler only costs the icon
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
