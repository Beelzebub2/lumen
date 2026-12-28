// Packs the built Lumen app into the setup, passes on the app's version, and gives the setup Lumen's icon.
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));

    // The app's version is the one in its Cargo.toml.
    let app_manifest = manifest.join("..").join("app").join("Cargo.toml");
    println!("cargo:rerun-if-changed={}", app_manifest.display());
    let text = fs::read_to_string(&app_manifest).expect("read the app's Cargo.toml");
    let version = text
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .find_map(|line| line.trim().strip_prefix("version = \"").and_then(|rest| rest.strip_suffix('"')))
        .expect("the app's Cargo.toml has a version");
    println!("cargo:rustc-env=LUMEN_APP_VERSION={version}");

    // The app is built first. With a shared CARGO_TARGET_DIR it sits next to this build's output.
    println!("cargo:rerun-if-env-changed=LUMEN_APP_EXE");
    let app = env::var_os("LUMEN_APP_EXE").map(PathBuf::from).unwrap_or_else(|| {
        // OUT_DIR is <profile>/build/<package>[/<hash>]/out: the app is in <profile>.
        let build = out.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == "build"));
        build.and_then(|dir| dir.parent()).expect("OUT_DIR sits inside the target folder").join("lumen-desktop.exe")
    });
    assert!(
        app.is_file(),
        "Build the PhoneDeskSync app first (cargo build --release in desktop/app), or set LUMEN_APP_EXE to its lumen-desktop.exe. Looked for {}",
        app.display()
    );
    println!("cargo:rerun-if-changed={}", app.display());

    let bytes = fs::read(&app).expect("read the PhoneDeskSync app");
    println!("cargo:rustc-env=LUMEN_APP_SIZE={}", bytes.len());
    let packed = File::create(out.join("lumen.exe.br")).expect("create the packed app");
    let mut writer = brotli::CompressorWriter::new(packed, 1 << 16, 11, 24);
    writer.write_all(&bytes).expect("pack the PhoneDeskSync app");
    writer.flush().expect("pack the PhoneDeskSync app");
    drop(writer);

    println!("cargo:rerun-if-changed=../kit/assets/icon.ico");
    println!("cargo:rerun-if-changed=../kit/assets/lumen.manifest");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../kit/assets/icon.ico")
        .set_manifest_file("../kit/assets/lumen.manifest")
        .set("ProductName", "PhoneDeskSync Setup")
        .set("FileDescription", "PhoneDeskSync Setup")
        .set("CompanyName", "PhoneDeskSync")
        .set("LegalCopyright", "GPL-3.0-only");
    if let Err(error) = resource.compile() {
        panic!("could not add the icon and manifest: {error}");
    }
}
