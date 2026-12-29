//! Package the web build at compile time. A headless build needs no Node tools.
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-env=GPROXY_TARGET={}",
        env::var("TARGET").unwrap()
    );
    if env::var("CARGO_CFG_TARGET_OS").unwrap() == "android" {
        // The second half of the static C++ library.
        println!("cargo:rustc-link-arg-bins=-lc++abi");
    }
    if env::var_os("CARGO_FEATURE_CONSOLE").is_none() {
        return;
    }
    let root = Path::new("../../console/dist");
    println!("cargo:rerun-if-changed={}", root.display());
    let built = fs::read_to_string(root.join("index.html")).unwrap_or_default();
    assert!(
        built.contains("<title>GPROXY</title>") && built.contains("/console/assets/"),
        "build the web console first with pnpm --dir console build"
    );
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("assets.rs");
    let mut out = fs::File::create(output).unwrap();
    writeln!(
        out,
        "fn asset(name:&str)->Option<(&'static str,&'static [u8])>{{match name {{"
    )
    .unwrap();
    emit(root, root, &mut out).expect("collect console assets");
    writeln!(out, "_=>None,}}}}").unwrap();
}

/// Include only the public web asset formats, never source maps or local config.
fn emit(root: &Path, dir: &Path, out: &mut fs::File) -> std::io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let file = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            emit(root, &file, out)?;
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let name = file
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .expect("UTF-8 asset path")
            .replace('\\', "/");
        let mime = match file.extension().and_then(|s| s.to_str()) {
            Some("html") if name == "index.html" => "text/html; charset=utf-8",
            Some("json") if name == "openapi.json" => "application/json",
            Some("txt") if name == "fonts-OFL.txt" => "text/plain; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("ico") => "image/x-icon",
            Some("webp") => "image/webp",
            Some("png") => "image/png",
            Some("woff2") => "font/woff2",
            Some("woff") => "font/woff",
            Some("webmanifest") => "application/manifest+json",
            _ => continue,
        };
        writeln!(
            out,
            "{name:?} => Some(({mime:?},include_bytes!({:?}))),",
            file.canonicalize()?
        )?;
    }
    Ok(())
}
