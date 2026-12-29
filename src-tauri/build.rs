fn main() {
    // Without this list any window may call any command. With it, a window may only call those in
    // its file in capabilities/. Taken from the handler, so a new command can't be forgotten.
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=capabilities");
    let lib = std::fs::read_to_string("src/lib.rs").expect("src/lib.rs");
    let list = lib.split("generate_handler![").nth(1).and_then(|l| l.split("])").next()).expect("the command list");
    let commands: Vec<&'static str> = list
        .split(',')
        .filter_map(|entry| entry.trim().rsplit("::").next())
        .filter(|name| !name.is_empty())
        .map(|name| &*name.to_string().leak())
        .collect();
    let manifest = tauri_build::AppManifest::new().commands(commands.leak());
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest)).expect("tauri build");
}
