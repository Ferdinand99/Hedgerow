//! On Windows: puts the app icon and the version info into hedgerow.exe. The icon is resource 1,
//! which gpui loads for its windows. Needs the resource compiler of the Windows SDK, which the
//! MSVC toolchain installs anyway.

fn main() {
    #[cfg(windows)]
    windows_resources();
}

#[cfg(windows)]
fn windows_resources() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Forward slashes: the path ends up in a .rc file, where backslashes are escapes.
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let icon = format!("{}/../../assets/icons/app/icon.ico", dir.replace('\\', "/"));
    println!("cargo:rerun-if-changed={icon}");
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&icon)
        .set("ProductName", "Hedgerow")
        .set("FileDescription", "Hedgerow")
        .set("CompanyName", "Opland Tech & Nettverk")
        .set("LegalCopyright", "Copyright 2026 Opland Tech & Nettverk");
    res.compile()
        .expect("embed the icon and version info in hedgerow.exe");
}
