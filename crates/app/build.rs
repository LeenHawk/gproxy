fn main() {
    #[cfg(feature = "desktop")]
    {
        println!("cargo:rerun-if-changed=../../console/dist-app");
        println!("cargo:rustc-check-cfg=cfg(phone)");
        let android = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "android");
        let ohos = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "ohos");
        // The Tauri branch for OpenHarmony calls it a desktop.
        if android || ohos {
            println!("cargo:rustc-cfg=phone");
        }
        // A declared command is denied unless a capability allows it.
        let commands = tauri_build::AppManifest::new().commands(match ohos {
            true => &["desktop_console_request", "save_file"],
            false => &["desktop_console_request"],
        });
        tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
            .expect("tauri build");
        // The static C++ library of the NDK comes in two parts.
        if android {
            println!("cargo:rustc-link-arg=-lc++abi");
        }
    }
}
