//! Build script for Windows manifest embedding

fn main() {
    println!("cargo:rerun-if-changed=updater.rc");
    println!("cargo:rerun-if-changed=updater.manifest");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("updater.rc", embed_resource::NONE);
    }
}
