//! Embeds the Pixora icon resource into Windows executables.
//!
//! The `.res` file is checked in (compiled from `assets/icon.rc` and
//! `assets/icon.ico`) so release builds need no resource compiler at build
//! time and no external crate dependencies.

fn main() {
    println!("cargo:rerun-if-changed=assets/pixora.res");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
            let resource = std::path::Path::new(&manifest_dir)
                .join("assets")
                .join("pixora.res");
            println!("cargo:rustc-link-arg={}", resource.display());
        }
    }
}
