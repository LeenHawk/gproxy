# Building packages

Run all commands from the repository root. Packages are built for the platform
they are built on, except for the [other targets](#other-targets).

| Package | Content |
| --- | --- |
| `gproxy-VERSION-TARGET.zip` | Server with the web console |
| `gproxy-headless-VERSION-TARGET.zip` | Server without the web console |
| `gproxy-desktop-VERSION-TARGET.zip` | Desktop application for updates |
| `gproxy-desktop-VERSION-TARGET.*` | Desktop installer |
| container image | Server with the web console |

## Requirements

- rustup. It installs the compiler named in `rust-toolchain.toml`.
- A C and C++ compiler, CMake, libclang, Perl and Go 1.25.8 or later. The
  bundled BoringSSL and OpenSSL need them. Windows also needs NASM.
- Node and pnpm in the versions named in `console/package.json`, except for the
  headless server.
- Python 3.10 or later for the packaging script.

On Debian and Ubuntu:

```sh
sudo apt-get install build-essential clang cmake libclang-dev perl pkg-config
```

The desktop application on Linux also needs:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libdbus-1-dev libayatana-appindicator3-dev librsvg2-dev patchelf xdg-utils
```

## Server

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build
python3 scripts/gproxy-package.py console headless manifest
```

The headless server does not need the two pnpm commands. To build an
executable without packaging it:

```sh
cargo build --locked --release -p cli --features console --bin gproxy
cargo build --locked --release -p cli --bin gproxy
```

Both commands write `target/release/gproxy`. A Linux executable needs a glibc
at least as new as the one it was built against.

### Other targets

`--target` builds the server for another target on Linux:

```sh
rustup target add riscv64gc-unknown-linux-gnu
python3 scripts/gproxy-package.py console --target riscv64gc-unknown-linux-gnu
```

| Target | Needs |
| --- | --- |
| `x86_64-`, `aarch64-` and `riscv64gc-unknown-linux-musl` | cargo-zigbuild 0.23.0 and Zig 0.16.0 |
| `riscv64gc-unknown-linux-gnu` | the same |
| `aarch64-` and `x86_64-linux-android` | cargo-ndk, and `ANDROID_NDK_HOME` |

`pip install cargo-zigbuild==0.23.0 ziglang==0.16.0` installs the first two. Install
them outside of the repository. The script starts the result to check its version,
which needs QEMU for a foreign processor. For riscv64 with glibc, `QEMU_LD_PREFIX`
names the directory of its libraries. Android programs are not started.

The musl executables are static. The Android ones are for a terminal such as Termux
on Android 7 or later.

## Desktop

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build:app
python3 scripts/gproxy-package.py desktop manifest
```

| Platform | Installers |
| --- | --- |
| Linux | `.deb`, `.rpm`, `.AppImage` |
| macOS | `.dmg` |
| Windows | `-setup.exe` |

The script downloads the Tauri bundler through pnpm. Tauri itself downloads the
AppImage and NSIS tools on first use. To build the executable without them:

```sh
cargo build --locked --release -p app --features desktop --bin gproxy-desktop
```

### Other targets of the application

`--target` builds the application for another target on Linux x86-64. Each needs the
Rust target from rustup, and the console from `build:app`.

| Target | Packages | Needs |
| --- | --- | --- |
| `x86_64-`, `aarch64-` and `riscv64gc-unknown-linux-musl` | Alpine `.apk` | clang, Docker |
| `riscv64gc-unknown-linux-gnu` | `.deb`, `.rpm` | clang, Docker |
| `aarch64-` and `x86_64-linux-android` | Android `.apk` | cargo-ndk, a JDK, `ANDROID_HOME`, `ANDROID_NDK_HOME` |
| `aarch64-unknown-linux-ohos` | `.hap` | the image `ghcr.io/leenhawk/tauri-harmony` and Go |

Docker provides the libraries of Alpine Linux 3.25 or Debian 13, which are kept in
`target/desktop-cross`. Set `ENGINE=podman` to use Podman. The Alpine application is
not static. Its package names the libraries it needs.

The two `.apk` formats have only the name in common. The Android and OpenHarmony
packages are not signed, and neither system installs them like that. For a test
device, sign the Android package with a key of your own:

```sh
zipalign -P 16 4 gproxy-desktop-VERSION-aarch64-linux-android.apk aligned.apk
apksigner sign --ks debug.keystore aligned.apk
```

The release job signs both, and the Alpine package, with the keys of gproxy 4
(`scripts/sign-packages.sh`). Android and OpenHarmony only update an application to a
package with the same key. For Alpine Linux, install the public key first:

```sh
install -Dm644 distribution/gproxy-alpine.rsa.pub /etc/apk/keys/gproxy-alpine.rsa.pub
apk add ./gproxy-desktop-VERSION-x86_64-unknown-linux-musl.apk
```

### Signatures

The installers for the desktop are not signed with a developer certificate. The macOS
application has an ad hoc signature, so Gatekeeper blocks a downloaded copy
until it is allowed in the privacy and security settings. Windows SmartScreen
shows a warning.

## Output

Packages go to `target/packages`, or to the directory given with `--out`. The
`manifest` step describes every file in that directory, so empty it before
building another version. It writes:

- `manifest.json`: the version, and the address, size and SHA-256 of each package.
- `SHA256SUMS`: check with `sha256sum --check SHA256SUMS` in that directory.

## Container image

```sh
docker build --tag gproxy:local .
scripts/gproxy-container-smoke.sh gproxy:local
```

Podman works as well; set `ENGINE=podman` for the second command. The script
starts the image on an empty volume, checks `/readyz` and the console, and stops
it. Add `--build-arg FEATURES=` for a headless image; the script does not
apply to it.

```sh
docker run --detach --name gproxy --stop-timeout 40 \
  --publish 127.0.0.1:8787:8787 --volume gproxy:/var/lib/gproxy \
  --env GPROXY_PUBLIC_BASE_URL=http://127.0.0.1:8787 gproxy:local
docker exec gproxy cat /var/lib/gproxy/admin.token
```

`GPROXY_PUBLIC_BASE_URL` is the address clients use. Without it the server logs a
warning and OAuth is off. The process runs as
user 65532, which must be able to write to a mounted host directory. It reads
`gproxy.toml` from the volume if present. The volume holds the master key next to
the database; back up both.

`deploy/compose.yaml` contains the same settings for Docker Compose.

## Update channels

The release runner signs the JSON manifest with Ed25519. The native app and
CLI pin the public key in `crates/cli/update-key.pub`. They check the signature,
channel, version and data version before selecting the package for the current target.
They check its length and SHA-256 before installing it. Package signing by
Windows or macOS is separate from this verification.

| Push | Channel | GitHub release |
| --- | --- | --- |
| `dev` | dev | `nightly` |
| `main` without a stable tag | beta | `staging` |
| Stable `vX.Y.Z` from main | release and beta | latest stable tag and `staging` |
| `vX.Y.Z-alpha.N` from `v5` | alpha | prerelease with that tag, and `alpha` |

An alpha never changes the `latest`, `staging` or `nightly` release, which are the
ones gproxy 4 reads.

The manifest has the format of gproxy 4. Its updater reads the first gproxy 5 release
like any other and replaces the executable, and the next start upgrades the database.
This covers the server and the desktop application on the targets that gproxy 5 is
built for. The MSIX package of gproxy 4 has to be replaced by hand.

`min_compatible_data_version` is the oldest data layout the release can upgrade. A
build with an older layout refuses it.

A tag run signs distinct manifests for release and beta. The version must
match the workspace. Other beta builds are numbered `X.Y.Z-beta.RUN` ahead of the
next patch release, and dev builds are identified by their commit. The build records
the repository URL, channel, commit and run number. A local build defaults to
the workspace repository and the release channel.

The `release` environment needs `UPDATE_SIGNING_PRIVATE_KEY_B64`, a base64-encoded
Ed25519 PEM key matching the pinned public key, and the keys that
`scripts/sign-packages.sh` names. Only the publication job receives them. Running
`python3 scripts/gproxy-package.py manifest` locally produces an unsigned inventory
that clients cannot install. Keep private keys out of build artifacts.

## CI

`.github/workflows/gproxy.yml` checks pull requests. Pushes to `v5` and
manual runs build internal artifacts only. The container images for Linux x86-64
and arm64 can be loaded with `docker load`. The publish job also pushes them as
one image to `ghcr.io/OWNER/gproxy`, tagged with the version and the channel, and
with `latest` for a stable version. The publish job uses the table above and uploads
only packages, `manifest.json` and `SHA256SUMS`.
