#!/usr/bin/env python3
"""Build gproxy packages. See distribution/README.md."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

import linux_desktop

ROOT = Path(__file__).resolve().parent.parent
RELEASE = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "release"
# The oldest data layout this version upgrades. 4 is gproxy 4.
OLDEST_DATA = 4
TAURI_CLI = "@tauri-apps/cli@2.13.1"
INSTALLERS = {
    ".deb": ".deb",
    ".rpm": ".rpm",
    ".AppImage": ".AppImage",
    ".dmg": ".dmg",
    ".exe": "-setup.exe",
}
# What the updater of the desktop application looks up. gproxy 4 knows the first two.
DESKTOP = {
    ".zip": "-tauri",
    ".deb": "-tauri-deb",
    ".rpm": "-tauri-rpm",
    ".AppImage": "-tauri-appimage",
    ".apk": "-tauri-apk",
    "-setup.exe": "-tauri-setup",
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
    folder = RELEASE
    command = ["cargo", "build"]
    if target != host_target():
        folder = RELEASE.parent / target / "release"
        command = ["cargo", "zigbuild", "--target", target]
    if "android" in target:
        # Android has no C++ library for programs outside of an application.
        os.environ["TARGET_BORING_BSSL_RUST_CPPLIB"] = "c++_static"
        # bindgen reads this name first. cargo-ndk leaves the API level out of the other one.
        sysroot = Path(os.environ["ANDROID_NDK_HOME"]) / "toolchains/llvm/prebuilt/linux-x86_64/sysroot"
        os.environ[f"BINDGEN_EXTRA_CLANG_ARGS_{target}"] = f"--target={target}24 --sysroot={sysroot}"
        command = ["cargo", "ndk", "--target", target, "--platform", "24", "build"]
    # The clang of zig needs it for the AVX-512 code of OpenSSL.
    os.environ.setdefault("CFLAGS_x86_64_unknown_linux_musl", "-mevex512")
    run(*command, "--locked", "--release", "-p", "cli", *features, "--bin", "gproxy")
    archive_cli(out, version, target, name, folder)


def archive_cli(out, version, target, name, folder):
    windows = "windows" in target
    binary = folder / ("gproxy.exe" if windows else "gproxy")
    if "android" not in target:
        reported = output(str(binary), "--version")
        if reported != f"gproxy {version}":
            sys.exit(f"{binary} reports {reported!r}, expected version {version}")

    stem = f"{name}-{version}-{target}"
    files = [binary, ROOT / "LICENSE", ROOT / "crates/cli/README.md", ROOT / "crates/cli/migration.md"]
    with zipfile.ZipFile(out / f"{stem}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        for file in files:
            archive.write(file, f"{stem}/{file.name}")


def build_desktop(out, version, target):
    stem = f"gproxy-desktop-{version}-{target}"
    folder = RELEASE
    options = []
    if target != host_target():
        folder = RELEASE.parent / target / "release"
        linux_desktop.prepare(target, RELEASE.parent / "desktop-cross" / target)
        # The AppImage tools do not know riscv64, and Tauri has no Alpine packages.
        options = ["--target", target]
        options += ["--no-bundle"] if target.endswith("-musl") else ["--bundles", "deb,rpm"]
    bundles = folder / "bundle"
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
        "pnpm", "dlx", TAURI_CLI, "build", "--ci", "--config", json.dumps(config), *options, "--", "--locked",
        cwd=ROOT / "crates/app",
    )
    archive_desktop(out / f"{stem}.zip", target, folder)
    if target.endswith("-musl"):
        linux_desktop.alpine_package(out / f"{stem}.apk", version, target, folder / "gproxy-desktop")
        return
    built = [file for file, stamp in installers().items() if previous.get(file) != stamp]
    if not built:
        sys.exit(f"tauri left no installer in {bundles}")
    for file in built:
        shutil.copy2(file, out / f"{stem}{INSTALLERS[file.suffix]}")


def archive_desktop(out, target, folder):
    """The layout of gproxy 4, whose updater installs these archives."""
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as archive:
        if target.endswith("apple-darwin"):
            app, = (folder / "bundle/macos").glob("*.app")
            for file in sorted(app.rglob("*")):
                archive.write(file, Path("GPROXY.app") / file.relative_to(app))
        elif "windows" in target:
            archive.write(folder / "gproxy-desktop.exe", "gproxy-desktop.exe")
        else:
            archive.write(folder / "gproxy-desktop", "usr/bin/gproxy-desktop")


def sha256(file):
    with file.open("rb") as stream:
        digest = hashlib.sha256()
        while chunk := stream.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def sign(payload):
    """The signing secret is available only in the publication job."""
    key = base64.b64decode(os.environ["UPDATE_SIGNING_PRIVATE_KEY_B64"], validate=True)
    trusted = (ROOT / "crates/cli/update-key.pub").read_text().strip()
    public = subprocess.check_output(
        ["openssl", "pkey", "-pubout", "-outform", "DER"], input=key,
    )
    if base64.b64encode(public[-32:]).decode() != trusted:
        sys.exit("update signing key does not match the public key in the binary")
    # Ed25519 is one-shot. OpenSSL needs a seekable payload file. Keep the
    # private key on stdin, never in an argument, artifact or temporary file.
    with tempfile.TemporaryDirectory() as directory:
        file = Path(directory) / "payload"
        file.write_text(payload, newline="\n")
        signature = subprocess.check_output(
            ["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin", "-in", file],
            input=key,
        )
    return base64.b64encode(signature).decode()


def artifact_key(name, version):
    """The target, then the edition."""
    for prefix, edition in [("gproxy-headless-", "-headless"), ("gproxy-desktop-", None), ("gproxy-", "")]:
        if name.startswith(prefix + version + "-"):
            rest = name.removeprefix(prefix + version + "-")
            if edition is not None:
                return rest.removesuffix(".zip") + edition
            for suffix, edition in DESKTOP.items():
                if rest.endswith(suffix):
                    return rest.removesuffix(suffix) + edition
    return None


def write_manifest(out, version, channel=None, tag=None):
    """The format of gproxy 4, so that its updater can read it."""
    generated = {"manifest.json", "SHA256SUMS"}
    packages = sorted(f for f in out.iterdir() if f.is_file() and f.name not in generated)
    if not packages:
        sys.exit(f"no packages in {out}")
    sums = [(sha256(f), f.name) for f in packages]
    releases = f"https://github.com/{os.environ.get('GITHUB_REPOSITORY', 'LeenHawk/gproxy')}/releases"
    tag = tag or f"v{version}"
    artifacts = [
        {
            "target_triple": key,
            "url": f"{releases}/download/{tag}/{file.name}",
            "sha256": digest,
            "size": file.stat().st_size,
        }
        for file, (digest, _) in zip(packages, sums)
        if (key := artifact_key(file.name, version))
    ]
    offered = version
    if channel == "dev":
        offered = output("git", "rev-parse", "HEAD")
    elif channel == "beta" and not os.environ["GITHUB_REF"].startswith("refs/tags/"):
        major, minor, patch = map(int, version.split("."))
        offered = f"{major}.{minor}.{patch + 1}-beta.{os.environ['GPROXY_BUILD_SEQUENCE']}"
    manifest = {
        "channel": channel or "release",
        "version": offered,
        "notes_url": f"{releases}/tag/{tag}",
        "min_compatible_data_version": OLDEST_DATA,
        "artifacts": artifacts,
        "signature": "",
    }
    if channel:
        lines = [manifest["channel"], offered, manifest["notes_url"], str(OLDEST_DATA)]
        lines += ["|".join(map(str, artifact.values())) for artifact in artifacts]
        manifest["signature"] = sign("".join(f"{line}\n" for line in lines))
    path = out / "manifest.json"
    path.write_text(json.dumps(manifest, indent=2) + "\n", newline="\n")
    sums.append((sha256(path), path.name))
    (out / "SHA256SUMS").write_text(
        "".join(f"{digest}  {name}\n" for digest, name in sums), newline="\n"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("steps", nargs="+", choices=["console", "headless", "desktop", "manifest"])
    parser.add_argument("--out", type=Path, default=ROOT / "target/packages")
    parser.add_argument("--target", default=host_target(),
                        help="cross-compile on Linux for this target")
    parser.add_argument("--channel", choices=["release", "beta", "dev", "alpha"],
                        help="sign the manifest for this channel (Linux release runner)")
    parser.add_argument("--tag", help="the release that holds the packages")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    version = workspace_version()
    for step in args.steps:
        if step == "console":
            build_cli(out, version, args.target, "gproxy", ["--features", "console"])
        elif step == "headless":
            build_cli(out, version, args.target, "gproxy-headless", [])
        elif step == "desktop":
            build_desktop(out, version, args.target)
        else:
            write_manifest(out, version, args.channel, args.tag)
    print(f"packages are in {out}")


if __name__ == "__main__":
    main()
