# Building packages

Run all commands from the repository root. Packages are built for the platform
they are built on; cross-compilation is not set up.

| Package | Content |
| --- | --- |
| `gpmux-VERSION-TARGET.tar.gz` | Server with the web console |
| `gpmux-headless-VERSION-TARGET.tar.gz` | Server without the web console |
| `gpmux-desktop-VERSION-TARGET.*` | Desktop installer |
| container image | Server with the web console |

On Windows the server archives are `.zip` files.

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
sudo apt-get install libwebkit2gtk-4.1-dev libdbus-1-dev librsvg2-dev patchelf xdg-utils
```

## Server

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build
python3 scripts/gpmux-package.py console headless manifest
```

The headless server does not need the two pnpm commands. To build an
executable without packaging it:

```sh
cargo build --locked --release -p cli --features console --bin gpmux
cargo build --locked --release -p cli --bin gpmux
```

Both commands write `target/release/gpmux`. A Linux executable needs a glibc
at least as new as the one it was built against.

## Desktop

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build:app
python3 scripts/gpmux-package.py desktop manifest
```

| Platform | Installers |
| --- | --- |
| Linux | `.deb`, `.rpm`, `.AppImage` |
| macOS | `.dmg` |
| Windows | `-setup.exe` |

The script downloads the Tauri bundler through pnpm. Tauri itself downloads the
AppImage and NSIS tools on first use. To build the executable without them:

```sh
cargo build --locked --release -p app --features desktop --bin gpmux-desktop
```

The installers are not signed with a developer certificate. The macOS
application has an ad hoc signature, so Gatekeeper blocks a downloaded copy
until it is allowed in the privacy and security settings. Windows SmartScreen
shows a warning.

## Output

Packages go to `target/packages`, or to the directory given with `--out`. The
`manifest` step describes every file in that directory, so empty it before
building another version. It writes:

- `manifest.json`: the version, the commit, and the name, size and SHA-256 of
  each package.
- `SHA256SUMS`: check with `sha256sum --check SHA256SUMS` in that directory.

## Container image

```sh
docker build --tag gpmux:local .
scripts/gpmux-container-smoke.sh gpmux:local
```

Podman works as well; set `ENGINE=podman` for the second command. The script
starts the image on an empty volume, checks `/readyz` and the console, and stops
it. Add `--build-arg FEATURES=` for a headless image; the script does not
apply to it.

```sh
docker run --detach --name gpmux --stop-timeout 40 \
  --publish 127.0.0.1:8787:8787 --volume gpmux:/var/lib/gpmux \
  --env GPMUX_PUBLIC_URL=http://127.0.0.1:8787 gpmux:local
docker exec gpmux cat /var/lib/gpmux/admin.token
```

`GPMUX_PUBLIC_URL` is the address clients use. The server does not start
without it, because it listens on all container interfaces. The process runs as
user 65532, which must be able to write to a mounted host directory. It reads
`gpmux.toml` from the volume if present. The volume holds the master key next to
the database; back up both.

`deploy/compose.yaml` contains the same settings for Docker Compose.

## CI

`.github/workflows/gpmux.yml` checks pull requests to `v5`. For pushes to `v5`
and manual runs it also builds the packages for Linux x86-64, macOS arm64 and
Windows x86-64, and the container image for Linux x86-64. They are workflow
artifacts, kept for seven days. The workflow does not publish anything.

GitHub offers manual runs only for workflows that exist on the default branch.
Load the image artifact with `docker load`.
