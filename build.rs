//! Puts the name, the version and the publisher of `lock` into the Windows program, so
//! that Windows and people can see in its file properties what it is.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    windows();
}

/// Only for the MSVC target: its Windows SDK brings the resource compiler. The GNU
/// toolchain often comes without one, and `cargo install` must keep working there.
#[cfg(windows)]
fn windows() {
    let target = |name: &str| std::env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" || target("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    // The version comes from Cargo.toml.
    winresource::WindowsResource::new()
        .set("ProductName", "lock")
        .set(
            "FileDescription",
            "lock, approval for changes to locked text",
        )
        .set("InternalName", "lock")
        .set("OriginalFilename", "lock.exe")
        .set("CompanyName", "dariodaddamio")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 dariodaddamio. MIT License.",
        )
        .compile()
        .expect("the Windows resource compiler, rc.exe, adds the version information");
}
