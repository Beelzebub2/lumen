// Gives lumen-desktop.exe Lumen's icon, its version details and a manifest (per-monitor DPI, modern controls).
fn main() {
    println!("cargo:rerun-if-changed=../kit/assets/icon.ico");
    println!("cargo:rerun-if-changed=../kit/assets/lumen.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../kit/assets/icon.ico")
        .set_manifest_file("../kit/assets/lumen.manifest")
        .set("ProductName", "Lumen")
        .set("FileDescription", "Lumen")
        .set("CompanyName", "Lumen")
        .set("LegalCopyright", "GPL-3.0-only");
    if let Err(error) = resource.compile() {
        panic!("could not add the icon and manifest: {error}");
    }
}
