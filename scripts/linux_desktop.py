"""Cross-compile the desktop application for Alpine Linux and for riscv64."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
ENGINE = os.environ.get("ENGINE", "docker")
ALPINE = "docker.io/library/alpine:3.25"
DEBIAN = "docker.io/library/debian:13"
ALPINE_ROOT = """
mkdir -p /sysroot/etc/apk
cp /etc/apk/repositories /sysroot/etc/apk/
apk add --root /sysroot --arch "$1" --keys-dir "/usr/share/apk/keys/$1" --initdb --no-scripts --no-cache \
    build-base gtk+3.0-dev webkit2gtk-4.1-dev libayatana-appindicator-dev librsvg-dev dbus-dev
"""
DEBIAN_ROOT = """
apt-get update
apt-get install -y --no-install-recommends mmdebstrap
mmdebstrap --mode=root --variant=extract --architectures="$1" --include=\
libc6-dev,libstdc++-14-dev,libwebkit2gtk-4.1-dev,libdbus-1-dev,libayatana-appindicator3-dev,librsvg2-dev \
    trixie /sysroot
"""
PACK = "tar -C /sysroot -cf /out/sysroot.tar lib usr/lib usr/include usr/share/pkgconfig"
ALPINE_PACKAGE = """
mkdir /files
tar -C /files -xf /out/files.tar
apk mkpkg --files /files --output /out/package.apk "$@"
"""


def container(image, folder, script, *arguments):
    """Run a script that leaves its result in /out, which is `folder`."""
    command = [ENGINE, "run", "--rm", "--volume", f"{folder}:/out", image, "sh", "-euc", script, "sh", *arguments]
    subprocess.run(command, check=True)


def is_alpine(target):
    return target.endswith("-musl")


def sysroot(target, folder):
    """The C libraries of the distribution, without their owners and scripts."""
    if folder.exists():
        return
    arch = target.split("-")[0].replace("riscv64gc", "riscv64")
    image, script = (ALPINE, ALPINE_ROOT) if is_alpine(target) else (DEBIAN, DEBIAN_ROOT)
    folder.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=folder.parent) as directory:
        container(image, directory, script + PACK, arch)
        partial = Path(directory) / "sysroot"
        partial.mkdir()
        subprocess.run(["tar", "-C", partial, "-xf", f"{directory}/sysroot.tar"], check=True)
        partial.rename(folder)


def prepare(target, work):
    """Point Cargo and the build scripts at the sysroot."""
    root = work / "sysroot"
    sysroot(target, root)
    arch = target.split("-")[0].replace("riscv64gc", "riscv64")
    triple = f"{arch}-alpine-linux-musl" if is_alpine(target) else f"{arch}-linux-gnu"
    rustc = subprocess.check_output(["rustc", "--print", "target-libdir"], cwd=ROOT, text=True)
    linker = Path(rustc.strip()).parent / "bin/gcc-ld/ld.lld"
    flags = f"--target={triple} --sysroot={root}"
    for name, compiler in [("cc", "clang"), ("c++", "clang++")]:
        script = work / name
        # The last target counts. The one cc adds does not find the files of GCC.
        script.write_text(
            f'#!/bin/sh\nexec {compiler} --ld-path={linker} -Wno-unused-command-line-argument "$@" {flags}\n'
        )
        script.chmod(0o755)
    libraries = ["usr/lib/pkgconfig", f"usr/lib/{triple}/pkgconfig", "usr/share/pkgconfig"]
    name = target.replace("-", "_")
    os.environ.update({
        f"CC_{name}": str(work / "cc"),
        f"CXX_{name}": str(work / "c++"),
        f"CARGO_TARGET_{name.upper()}_LINKER": str(work / "cc"),
        f"BINDGEN_EXTRA_CLANG_ARGS_{name}": flags,
        "PKG_CONFIG_ALLOW_CROSS": "1",
        "PKG_CONFIG_SYSROOT_DIR": str(root),
        "PKG_CONFIG_LIBDIR": ":".join(str(root / library) for library in libraries),
    })
    if is_alpine(target):
        os.environ[f"CARGO_TARGET_{name.upper()}_RUSTFLAGS"] = "-C target-feature=-crt-static"


def alpine_package(out, version, target, binary):
    """An APKv3 package under the name of the one of gproxy 4, which it upgrades."""
    sections = subprocess.check_output(["readelf", "--dynamic", binary], text=True)
    needed = re.findall(r"\(NEEDED\).*\[(.+)\]", sections)
    # The tray library is loaded at run time.
    depends = [f"so:{name}" for name in needed] + ["libayatana-appindicator", "librsvg"]
    number, _, pre = version.partition("-")
    info = {
        "name": "gproxy-desktop",
        "version": number + (f"_{pre.replace('.', '')}" if pre else "") + "-r0",
        "arch": target.split("-")[0].replace("riscv64gc", "riscv64"),
        "license": "AGPL-3.0-or-later",
        "description": "GPROXY desktop application",
        "url": "https://github.com/LeenHawk/gproxy",
        "depends": " ".join(depends),
    }
    with tempfile.TemporaryDirectory(dir=binary.parent) as directory:
        files = Path(directory)
        for source, place, mode in [
            (binary, "usr/bin/gproxy-desktop", 0o755),
            (ROOT / "LICENSE", "usr/share/licenses/gproxy-desktop/LICENSE", 0o644),
            (ROOT / "crates/app/icons/icon.png", "usr/share/icons/hicolor/512x512/apps/gproxy-desktop.png", 0o644),
            (ROOT / "distribution/gproxy-desktop.desktop", "usr/share/applications/gproxy-desktop.desktop", 0o644),
        ]:
            path = files / place
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, path)
            path.chmod(mode)
        tar = ["tar", "-C", files, "--owner=0", "--group=0", "--mode=go-w", "-cf", files / "files.tar", "usr"]
        subprocess.run(tar, check=True)
        arguments = [part for key, value in info.items() for part in ("--info", f"{key}:{value}")]
        container(ALPINE, files, ALPINE_PACKAGE, *arguments)
        shutil.copyfile(files / "package.apk", out)
