fn main() {
    #[cfg(feature = "desktop")]
    {
        println!("cargo:rerun-if-changed=../../console/dist-app");
        // A declared command is denied unless a capability allows it.
        let commands = tauri_build::AppManifest::new().commands(&["desktop_console_request"]);
        tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
            .expect("tauri build");
    }
}
