fn main() {
    // TARGET describes the produced binary; cfg(windows) would describe the macOS build host.
    if std::env::var("TARGET").unwrap_or_default().contains("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version is required");
        let mut parts = version.split('.');
        let (major, minor, patch) = (parts.next().unwrap_or("0"), parts.next().unwrap_or("0"), parts.next().unwrap_or("0"));
        let definitions = [
            format!("VERSION_MAJOR={major}"), format!("VERSION_MINOR={minor}"), format!("VERSION_PATCH={patch}"),
            format!("VERSION_STRING=\\\"{major}.{minor}.{patch}.0\\\""),
        ];
        if let Err(error) = embed_resource::compile("status.rc", &definitions).manifest_required() {
            panic!("Failed to embed required Windows resources: {error}");
        }
    }
    for file in ["status.rc", "status.manifest", "../icons/icon.ico"] { println!("cargo:rerun-if-changed={file}"); }
}
