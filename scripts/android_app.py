"""Build the Android application."""

import os
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parent.parent
PROJECT = ROOT / "crates/app/android"
PACKAGE = "com.leenhawk.gproxy.desktop"
LIBRARY = "gproxy_app"
ABIS = {"aarch64-linux-android": "arm64-v8a", "x86_64-linux-android": "x86_64"}


def cargo(target, api):
    """The command of cargo-ndk, with what the C and C++ code needs."""
    # Android has no C++ library for programs outside of an application.
    os.environ["TARGET_BORING_BSSL_RUST_CPPLIB"] = "c++_static"
    # bindgen reads this name first. cargo-ndk leaves the API level out of the other one.
    sysroot = Path(os.environ["ANDROID_NDK_HOME"]) / "toolchains/llvm/prebuilt/linux-x86_64/sysroot"
    os.environ[f"BINDGEN_EXTRA_CLANG_ARGS_{target}"] = f"--target={target}{api} --sysroot={sysroot}"
    return ["cargo", "ndk", "--target", target, "--platform", str(api)]


def build(out, version, target, folder):
    """An unsigned package. Android only installs it once it is signed."""
    source = PROJECT / "app/src/main"
    generated = source / "java" / PACKAGE.replace(".", "/") / "generated"
    generated.mkdir(exist_ok=True)
    command = [
        *cargo(target, 28), "rustc", "--locked", "--release", "-p", "app",
        "--features", "desktop", "--lib", "--crate-type", "cdylib",
    ]
    env = {
        **os.environ,
        "CARGO_PROFILE_RELEASE_STRIP": "symbols",
        "TAURI_ANDROID_PROJECT_PATH": str(PROJECT),
        "WRY_ANDROID_PACKAGE": PACKAGE,
        "WRY_ANDROID_LIBRARY": LIBRARY,
        "WRY_ANDROID_KOTLIN_FILES_OUT_DIR": str(generated),
    }
    subprocess.run(command, cwd=ROOT, env=env, check=True)
    libraries = source / "jniLibs"
    shutil.rmtree(libraries, ignore_errors=True)
    (libraries / ABIS[target]).mkdir(parents=True)
    shutil.copy2(folder / f"lib{LIBRARY}.so", libraries / ABIS[target])
    channel = os.environ.get("GPROXY_BUILD_CHANNEL", "release")
    options = [f"-PgproxyVersion={version}", f"-PgproxyChannel={channel}"]
    subprocess.run(["./gradlew", "--no-daemon", *options, "assembleRelease"], cwd=PROJECT, env=env, check=True)
    shutil.copy2(PROJECT / "app/build/outputs/apk/release/app-release-unsigned.apk", out)
