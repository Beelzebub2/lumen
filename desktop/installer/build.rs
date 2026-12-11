// Packs the built Lumen app into the setup, and passes on the app's version and identifier.
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));

    let config_path = manifest.join("..").join("src-tauri").join("tauri.conf.json");
    println!("cargo:rerun-if-changed={}", config_path.display());
    let config: serde_json::Value = serde_json::from_slice(&fs::read(&config_path).expect("read the app's tauri.conf.json"))
        .expect("parse the app's tauri.conf.json");
    let text = |pointer: &str| {
        config
            .pointer(pointer)
            .and_then(|value| value.as_str())
            .unwrap_or_else(|| panic!("the app's tauri.conf.json has no {pointer}"))
            .to_owned()
    };
    println!("cargo:rustc-env=LUMEN_APP_VERSION={}", text("/version"));
    println!("cargo:rustc-env=LUMEN_APP_IDENTIFIER={}", text("/identifier"));
    println!("cargo:rustc-env=LUMEN_APP_PUBLISHER={}", text("/bundle/publisher"));

    // The setup's own pages are built into it; rebuild it when any of them changes.
    println!("cargo:rerun-if-changed={}", manifest.join("ui").display());

    // The app is built first (npm run build). With a shared CARGO_TARGET_DIR it sits next to this build's output.
    println!("cargo:rerun-if-env-changed=LUMEN_APP_EXE");
    let app = env::var_os("LUMEN_APP_EXE").map(PathBuf::from).unwrap_or_else(|| {
        out.ancestors().nth(3).expect("OUT_DIR sits inside the target folder").join("lumen-desktop.exe")
    });
    assert!(
        app.is_file(),
        "Build the Lumen app first (npm run build), or set LUMEN_APP_EXE to its lumen-desktop.exe. Looked for {}",
        app.display()
    );
    println!("cargo:rerun-if-changed={}", app.display());

    let bytes = fs::read(&app).expect("read the Lumen app");
    println!("cargo:rustc-env=LUMEN_APP_SIZE={}", bytes.len());
    let packed = File::create(out.join("lumen.exe.br")).expect("create the packed app");
    let mut writer = brotli::CompressorWriter::new(packed, 1 << 16, 11, 24);
    writer.write_all(&bytes).expect("pack the Lumen app");
    writer.flush().expect("pack the Lumen app");
    drop(writer);

    tauri_build::build();
}
