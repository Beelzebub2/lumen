fn main() {
    // The pages are built into the app; rebuild it when any of them changes.
    println!("cargo:rerun-if-changed=../ui");
    tauri_build::build()
}
