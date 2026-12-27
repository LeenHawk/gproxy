# Building packages

Run all commands from the repository root. Packages are built for the platform
they are built on; cross-compilation is not set up.

| Package | Content |
| --- | --- |
| `gyrcora-VERSION-TARGET.tar.gz` | Server with the web console |
| `gyrcora-headless-VERSION-TARGET.tar.gz` | Server without the web console |
| `gyrcora-desktop-VERSION-TARGET.*` | Desktop installer |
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
sudo apt-get install libwebkit2gtk-4.1-dev libdbus-1-dev libayatana-appindicator3-dev librsvg2-dev patchelf xdg-utils
```

## Server

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build
python3 scripts/gyrcora-package.py console headless manifest
```

The headless server does not need the two pnpm commands. To build an
executable without packaging it:

```sh
cargo build --locked --release -p cli --features console --bin gyrcora
cargo build --locked --release -p cli --bin gyrcora
```

Both commands write `target/release/gyrcora`. A Linux executable needs a glibc
at least as new as the one it was built against.

## Desktop

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build:app
python3 scripts/gyrcora-package.py desktop manifest
```

| Platform | Installers |
| --- | --- |
| Linux | `.deb`, `.rpm`, `.AppImage` |
| macOS | `.dmg` for installation and `.app.tar.gz` for updates |
| Windows | `-setup.exe` |

The script downloads the Tauri bundler through pnpm. Tauri itself downloads the
AppImage and NSIS tools on first use. To build the executable without them:

```sh
cargo build --locked --release -p app --features desktop --bin gyrcora-desktop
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
docker build --tag gyrcora:local .
scripts/gyrcora-container-smoke.sh gyrcora:local
```

Podman works as well; set `ENGINE=podman` for the second command. The script
starts the image on an empty volume, checks `/readyz` and the console, and stops
it. Add `--build-arg FEATURES=` for a headless image; the script does not
apply to it.

```sh
docker run --detach --name gyrcora --stop-timeout 40 \
  --publish 127.0.0.1:8787:8787 --volume gyrcora:/var/lib/gyrcora \
  --env GYRCORA_PUBLIC_URL=http://127.0.0.1:8787 gyrcora:local
docker exec gyrcora cat /var/lib/gyrcora/admin.token
```

`GYRCORA_PUBLIC_URL` is the address clients use. The server does not start
without it, because it listens on all container interfaces. The process runs as
user 65532, which must be able to write to a mounted host directory. It reads
`gyrcora.toml` from the volume if present. The volume holds the master key next to
the database; back up both.

`deploy/compose.yaml` contains the same settings for Docker Compose.

## Update channels

The release runner signs the JSON manifest with Ed25519. The native app and
CLI pin the public key in `crates/cli/update-key.pub`. They check the signature,
channel and major version before selecting the package for the current target.
They check its length and SHA-256 before installing it. Package signing by
Windows or macOS is separate from this verification.

| Push | Channel | GitHub release |
| --- | --- | --- |
| `dev` | dev | `nightly` |
| `main` without a stable tag | beta | `staging` |
| Stable `vX.Y.Z` from main | release and beta | latest stable tag and `staging` |
| `vX.Y.Z-alpha.N` from `v5` | alpha | prerelease with that tag, and `alpha` |

An alpha never changes the `latest`, `staging` or `nightly` release. gproxy 4
reads only these, so it does not update to an alpha. A gyrcora build that finds a
gproxy 4 manifest on a channel reports that there is no newer version.

A tag run signs distinct manifests for release and beta. The version must
match the workspace. Rolling channels also use the signed workflow run
number to order different commits with the same version. The build records
the repository URL, channel, commit and sequence. A local build defaults to
the workspace repository and the release channel.

The `release` environment needs `UPDATE_SIGNING_PRIVATE_KEY_B64`, a
base64-encoded Ed25519 PEM key matching the pinned public key. Only the
publication job receives it. Running `python3 scripts/gyrcora-package.py manifest`
locally produces an unsigned inventory that clients cannot install. Keep
private keys out of build artifacts.

## CI

`.github/workflows/gyrcora.yml` checks pull requests. Pushes to `v5` and
manual runs build internal artifacts only. Packages cover Linux and macOS on
x86-64 and arm64, and Windows on x86-64. The container images for Linux x86-64
and arm64 can be loaded with `docker load`. The publish job also pushes them as
one image to `ghcr.io/OWNER/gyrcora`, tagged with the version and the channel, and
with `latest` for a stable version. The publish job uses the table above and uploads
only packages, `manifest.json` and `SHA256SUMS`.
