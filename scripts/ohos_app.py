"""Build the OpenHarmony application. Runs in the image ghcr.io/leenhawk/tauri-harmony,
which has the SDK of Huawei and a branch of Tauri for this system."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parent.parent
TARGET = "aarch64-unknown-linux-ohos"
LIBRARY = "libgproxy_app.so"


def overlay(work, sources):
    """A copy of the workspace that uses the Tauri branch of the image."""
    source = work / "source"
    shutil.rmtree(source, ignore_errors=True)
    files = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "crates", "Cargo.*", "rust-toolchain.toml"],
        cwd=ROOT, text=True,
    )
    for name in filter(None, files.split("\0")):
        if (ROOT / name).is_file():
            (source / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, source / name)
    shutil.copytree(ROOT / "console/dist-app", source / "console/dist-app")

    crates = sources / "tauri/crates"
    manifest = source / "Cargo.toml"
    text = re.sub(
        r"^tauri = .*$",
        f'tauri = {{ path = "{crates}/tauri", default-features = false }}',
        manifest.read_text(), flags=re.MULTILINE,
    )
    patches = {name: crates / name for name in [
        "tauri", "tauri-build", "tauri-codegen", "tauri-macros", "tauri-runtime", "tauri-runtime-wry", "tauri-utils",
    ]}
    patches |= {name: sources / name for name in ["wry", "tao"]}
    # [patch.crates-io] is the last table.
    text += "".join(f'{name} = {{ path = "{path}" }}\n' for name, path in patches.items())
    manifest.write_text(text)
    # The plugins need a newer Tauri, and this application has none of them.
    app = source / "crates/app/Cargo.toml"
    app.write_text(re.sub(r'^(tauri-plugin-[a-z-]+ = .*| *"dep:tauri-plugin-.*)\n', "", app.read_text(), flags=re.MULTILINE))
    return source


def environment(work, native):
    name = TARGET.replace("-", "_")
    flags = f"--target=aarch64-linux-ohos --sysroot={native}/sysroot"
    for wrapper, compiler in [("cc", "clang"), ("c++", "clang++")]:
        script = work / wrapper
        script.write_text(f'#!/bin/sh\nexec {native}/llvm/bin/{compiler} {flags} -D__MUSL__ "$@"\n')
        script.chmod(0o755)
    return {
        **os.environ,
        "CARGO_TARGET_DIR": str(work / "target"),
        "CARGO_PROFILE_RELEASE_STRIP": "symbols",
        "OHOS_ARCH": "arm64-v8a",
        "OHOS_NATIVE_HOME": str(native),
        "OHOS_NDK_HOME": str(native.parent),
        f"CC_{name}": str(work / "cc"),
        f"CXX_{name}": str(work / "c++"),
        f"AR_{name}": f"{native}/llvm/bin/llvm-ar",
        f"RANLIB_{name}": f"{native}/llvm/bin/llvm-ranlib",
        f"CXXSTDLIB_{name}": "c++",
        f"CARGO_TARGET_{name.upper()}_LINKER": str(work / "cc"),
        f"BINDGEN_EXTRA_CLANG_ARGS_{name}": flags,
        f"CMAKE_TOOLCHAIN_FILE_{name}": str(ROOT / "scripts/cmake/ohos.cmake"),
        "BORING_BSSL_RUST_CPPLIB": "c++",
    }


def build(out, version, work):
    """An unsigned package. The system only installs it once it is signed."""
    sources = Path(os.environ["OHOS_TAURI_SOURCES"])
    native = Path(os.environ["OHOS_HOME"]) / "native"
    work.mkdir(parents=True, exist_ok=True)
    source = overlay(work, sources)
    env = environment(work, native)
    command = [
        "cargo", "rustc", "--release", "-p", "app", "--features", "desktop",
        "--target", TARGET, "--lib", "--crate-type", "cdylib",
    ]
    subprocess.run(command, cwd=source, env=env, check=True)

    project = source / "crates/app/ohos"
    libraries = project / "entry/libs/arm64-v8a"
    libraries.mkdir(parents=True)
    shutil.copy2(work / "target" / TARGET / "release" / LIBRARY, libraries)
    shutil.copy2(native / "llvm/lib/aarch64-linux-ohos/libc++_shared.so", libraries)
    icon = ROOT / "crates/app/icons/icon.png"
    resources = project / "entry/src/main/resources"
    (resources / "rawfile").mkdir()
    for place in [
        project / "AppScope/resources/base/media/foreground.png",
        resources / "base/media/foreground.png",
        resources / "base/media/startIcon.png",
        resources / "rawfile/icon.png",
    ]:
        shutil.copyfile(icon, place)
    major, minor, patch = map(int, version.split("-")[0].split("."))
    (project / "AppScope/app.json5").write_text(json.dumps({"app": {
        # The ID of gproxy 4, so that this updates it.
        "bundleName": "com.leenhawk.gproxy.desktop",
        "vendor": "LeenHawk",
        "versionCode": major * 1_000_000 + minor * 1_000 + patch,
        "versionName": version,
        "icon": "$media:layered_image",
        "label": "$string:app_name",
    }}))
    # The ArkTS half of the branch, in the version of its Rust half.
    ability = work / "ability"
    shutil.rmtree(ability, ignore_errors=True)
    shutil.copytree(sources / "ability", ability, symlinks=True)
    subprocess.run(["bash", "scripts/pack.sh"], cwd=ability, check=True)
    archive, = ability.glob("*.har")
    shutil.copyfile(archive, project / "ability.har")
    subprocess.run(["ohpm", "install", "--all"], cwd=project, env=env, check=True)
    subprocess.run(
        ["hvigorw", "--mode", "module", "assembleHap", "-p", "product=default", "-p", "buildMode=release", "--no-daemon"],
        cwd=project, env=env, check=True,
    )
    shutil.copyfile(project / "entry/build/default/outputs/default/entry-default-unsigned.hap", out)
