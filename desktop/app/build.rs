// Gives lumen-desktop.exe Lumen's icon, its version details and a manifest (per-monitor DPI, modern controls), and
// packs in the module that shows the phone in the Start menu.
use std::path::PathBuf;
use std::{env, fs};

/// The panel's module is built first, in a profile of its own; its output sits next to this build's.
fn start_module() {
    println!("cargo:rerun-if-env-changed=LUMEN_START_DLL");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let module = env::var_os("LUMEN_START_DLL").map(PathBuf::from).unwrap_or_else(|| {
        // OUT_DIR is <target>/<profile>/build/<package>[/<hash>]/out.
        let build = out.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == "build"));
        build.and_then(|dir| dir.parent()?.parent()).expect("OUT_DIR sits inside the target folder").join("start").join("lumen_start.dll")
    });
    let packed = out.join("lumen_start.dll");
    if module.is_file() {
        println!("cargo:rerun-if-changed={}", module.display());
        fs::copy(&module, packed).expect("pack the Start menu panel");
        return;
    }
    let missing = format!("the Start menu panel is not built (node desktop/scripts/build-start.mjs); looked for {}", module.display());
    assert!(env::var("PROFILE").as_deref() != Ok("release"), "{missing}");
    println!("cargo:warning={missing}. This PhoneDeskSync goes without it.");
    fs::write(packed, []).expect("write an empty panel");
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn manifest_file() -> PathBuf {
    println!("cargo:rerun-if-env-changed=LUMEN_MSIX_NAME");
    println!("cargo:rerun-if-env-changed=LUMEN_MSIX_PUBLISHER");
    println!("cargo:rerun-if-env-changed=LUMEN_MSIX_APP_ID");
    let base = PathBuf::from("../kit/assets/lumen.manifest");
    let (Ok(name), Ok(publisher)) = (env::var("LUMEN_MSIX_NAME"), env::var("LUMEN_MSIX_PUBLISHER")) else {
        return base;
    };
    if name.trim().is_empty() || publisher.trim().is_empty() {
        return base;
    }
    let app_id = env::var("LUMEN_MSIX_APP_ID").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "Lumen".into());
    let xml = fs::read_to_string(&base).expect("read lumen.manifest");
    let msix_tag = format!(
        "  <msix xmlns=\"urn:schemas-microsoft-com:msix.v1\" publisher=\"{}\" packageName=\"{}\" applicationId=\"{}\" />\n</assembly>",
        xml_escape(publisher.trim()),
        xml_escape(name.trim()),
        xml_escape(app_id.trim()),
    );
    let patched = xml.replace("</assembly>", &msix_tag);
    assert!(patched != xml, "lumen.manifest missing </assembly>");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo")).join("lumen.manifest");
    fs::write(&out, patched).expect("write patched lumen.manifest");
    out
}

fn main() {
    println!("cargo:rerun-if-changed=../kit/assets/icon.ico");
    println!("cargo:rerun-if-changed=../kit/assets/lumen.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    start_module();
    let manifest = manifest_file();
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../kit/assets/icon.ico")
        .set_manifest_file(manifest.to_str().expect("utf-8 manifest path"))
        .set("ProductName", "PhoneDeskSync")
        .set("FileDescription", "PhoneDeskSync")
        .set("CompanyName", "PhoneDeskSync")
        .set("LegalCopyright", "GPL-3.0-only");
    if let Err(error) = resource.compile() {
        panic!("could not add the icon and manifest: {error}");
    }
}
