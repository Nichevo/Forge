//! On Windows, give the programs a name, publisher details and the Forge
//! icon. Programs without them look more suspicious to antivirus tools.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo");
    let icon = std::path::Path::new(&dir).join("../../installer/forge.ico");
    // Icon 2: the same with an orange dot, for the tray when something
    // waits for you.
    let dot = std::path::Path::new(&dir).join("../../installer/forge-attention.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed={}", dot.display());
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&icon.to_string_lossy())
        .set_icon_with_id(&dot.to_string_lossy(), "2")
        .set("ProductName", "Forge")
        .set("FileDescription", "Forge background service and window")
        .set("CompanyName", "Forge contributors")
        .set("LegalCopyright", "Forge contributors");
    if let Err(e) = res.compile() {
        // A missing resource compiler should not stop a build.
        println!("cargo:warning=could not add Windows version details: {e}");
    }
}
