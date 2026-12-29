fn main() {
    // Where `cargo run` finds the web build; empty in a release, so no folder name ships.
    let dev = std::env::var("PROFILE").is_ok_and(|p| p == "debug");
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let web = if dev { format!("{root}/../../apps/web/dist") } else { "apps/web/dist".into() };
    println!("cargo::rustc-env=COWORK_DEV_WEB={web}");
    println!("cargo::rerun-if-changed=build.rs");
}
