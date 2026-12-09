//! Build script for Windows manifest embedding

fn main() {
    if std::env::var_os("CARGO_FEATURE_RECOVERY_FAULT_TESTS").is_some()
        && std::env::var_os("CARGO_FEATURE_WIN7_LAB").is_none() {
        panic!("Fault injection requires an explicit isolated lab build");
    }
    println!("cargo:rerun-if-changed=updater.rc");
    println!("cargo:rerun-if-changed=updater.manifest");
    println!("cargo:rerun-if-env-changed=RC_x86_64_win7_windows_msvc");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if std::env::var("TARGET").as_deref() == Ok("x86_64-win7-windows-msvc") {
            assert!(std::env::var_os("RC_x86_64_win7_windows_msvc").is_some(), "Win7 lab requires explicit resource compiler");
        }
        embed_resource::compile("updater.rc", embed_resource::NONE);
        if std::env::var("TARGET").as_deref() == Ok("x86_64-win7-windows-msvc") {
            let resource=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("updater.lib");
            assert!(resource.is_file(), "Win7 updater manifest compilation failed");
        }
    }
}
