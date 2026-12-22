//! Embeds the logo only when the PNG is present, so a checkout without
//! `assets/` still builds.

const LOGO: &str = "assets/claudia-128.png";

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_logo)");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={LOGO}");
    if std::path::Path::new(LOGO).is_file() {
        println!("cargo::rustc-cfg=has_logo");
    }
}
