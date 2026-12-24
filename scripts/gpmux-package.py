#!/usr/bin/env python3
"""Build gpmux packages for the host platform. See distribution/README.md."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parent.parent
RELEASE = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "release"
TAURI_CLI = "@tauri-apps/cli@2.13.1"
INSTALLERS = {
    ".deb": ".deb",
    ".rpm": ".rpm",
    ".AppImage": ".AppImage",
    ".dmg": ".dmg",
    ".exe": "-setup.exe",
}


def output(*command):
    return subprocess.check_output(command, cwd=ROOT, text=True).strip()


def run(*command, cwd=ROOT):
    # Windows installs pnpm as a .cmd file, which needs its full name.
    program = shutil.which(command[0]) or sys.exit(f"{command[0]} is not installed")
    env = {"CARGO_PROFILE_RELEASE_STRIP": "symbols", **os.environ}
    subprocess.run([program, *command[1:]], cwd=cwd, env=env, check=True)


def workspace_version():
    metadata = json.loads(output("cargo", "metadata", "--no-deps", "--format-version=1"))
    return next(p["version"] for p in metadata["packages"] if p["name"] == "cli")


def host_target():
    lines = output("rustc", "-vV").splitlines()
    return next(line[6:] for line in lines if line.startswith("host: "))


def build_cli(out, version, target, name, features):
    run("cargo", "build", "--locked", "--release", "-p", "cli", *features, "--bin", "gpmux")
    archive_cli(out, version, target, name)


def archive_cli(out, version, target, name):
    windows = "windows" in target
    binary = RELEASE / ("gpmux.exe" if windows else "gpmux")
    reported = output(str(binary), "--version")
    if reported != f"gpmux {version}":
        sys.exit(f"{binary} reports {reported!r}, expected version {version}")

    stem = f"{name}-{version}-{target}"
    files = [binary, ROOT / "LICENSE", ROOT / "crates/cli/README.md", ROOT / "crates/cli/migration.md"]
    if windows:
        with zipfile.ZipFile(out / f"{stem}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
            for file in files:
                archive.write(file, f"{stem}/{file.name}")
        return

    def normalize(entry):
        entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        entry.mode = 0o755 if entry.name.endswith("/gpmux") else 0o644
        return entry

    with tarfile.open(out / f"{stem}.tar.gz", "w:gz") as archive:
        for file in files:
            archive.add(file, f"{stem}/{file.name}", filter=normalize)


def build_desktop(out, version, target):
    bundles = RELEASE / "bundle"
    # Preserve earlier artifacts in a shared target directory. Only copy
    # installers the current run actually wrote.
    def installers():
        return {
            file: file.stat().st_mtime_ns
            for file in bundles.glob("*/*")
            if file.suffix in INSTALLERS and file.is_file()
        }

    previous = installers()
    # Apple silicon refuses unsigned code, so sign ad hoc.
    config = {"bundle": {"macOS": {"signingIdentity": "-"}}}
    # tauri runs `cargo build --release --features desktop` in the app crate.
    run(
        "pnpm", "dlx", TAURI_CLI, "build", "--ci", "--config", json.dumps(config), "--", "--locked",
        cwd=ROOT / "crates/app",
    )
    built = [file for file, stamp in installers().items() if previous.get(file) != stamp]
    if not built:
        sys.exit(f"tauri left no installer in {bundles}")
    for file in built:
        shutil.copy2(file, out / f"gpmux-desktop-{version}-{target}{INSTALLERS[file.suffix]}")


def sha256(file):
    with file.open("rb") as stream:
        digest = hashlib.sha256()
        while chunk := stream.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def write_manifest(out, version):
    generated = {"manifest.json", "SHA256SUMS"}
    packages = sorted(f for f in out.iterdir() if f.is_file() and f.name not in generated)
    if not packages:
        sys.exit(f"no packages in {out}")
    entries = [{"name": f.name, "size": f.stat().st_size, "sha256": sha256(f)} for f in packages]
    manifest = {"version": version, "commit": output("git", "rev-parse", "HEAD"), "files": entries}
    path = out / "manifest.json"
    path.write_text(json.dumps(manifest, indent=2) + "\n", newline="\n")
    sums = [(entry["sha256"], entry["name"]) for entry in entries] + [(sha256(path), path.name)]
    (out / "SHA256SUMS").write_text(
        "".join(f"{digest}  {name}\n" for digest, name in sums), newline="\n"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("steps", nargs="+", choices=["console", "headless", "desktop", "manifest"])
    parser.add_argument("--out", type=Path, default=ROOT / "target/packages")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    version = workspace_version()
    for step in args.steps:
        if step == "console":
            build_cli(out, version, host_target(), "gpmux", ["--features", "console"])
        elif step == "headless":
            build_cli(out, version, host_target(), "gpmux-headless", [])
        elif step == "desktop":
            build_desktop(out, version, host_target())
        else:
            write_manifest(out, version)
    print(f"packages are in {out}")


if __name__ == "__main__":
    main()
