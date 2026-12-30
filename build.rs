//! Puts the app icon into the Windows `.exe` files.

fn main() {
    println!("cargo:rerun-if-changed=packaging/windows");
    // The GNU toolchain has no resource compiler, so only the MSVC build gets the icon.
    // `cargo xtask dist` always uses MSVC.
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        embed_resource::compile("packaging/windows/l99screen.rc", embed_resource::NONE)
            .manifest_required()
            .expect("the resource compiler failed");
    }
}
