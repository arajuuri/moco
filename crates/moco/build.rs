//! Linker settings for macOS 10.7 (Lion) compatibility.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // Rust 1.86+ forces a 10.12 minimum even when MACOSX_DEPLOYMENT_TARGET=10.7 is set;
        // passing -mmacosx-version-min=10.7 overrides rustc's flag for the final binary.
        println!("cargo::rustc-link-arg-bin=moco=-mmacosx-version-min=10.7");
    }
}
