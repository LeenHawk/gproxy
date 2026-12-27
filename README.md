# gyrcora

A gateway for LLM APIs. One listener serves the OpenAI, Claude and Gemini
protocols and management, and routes requests to the configured vendors.

Version 5 is under development. Alpha packages are GitHub prereleases. gproxy 4
does not update to them.

## Run from source

The build needs rustup, a C and C++ compiler, CMake, libclang, Perl and Go.
rustup installs the compiler named in `rust-toolchain.toml`.

```sh
cargo run --release -p cli --bin gyrcora
```

This starts the server without a web console on `127.0.0.1:8787`.

With the web console, which also needs Node and pnpm:

```sh
pnpm --dir console install --frozen-lockfile
pnpm --dir console build
cargo run --release -p cli --features console --bin gyrcora
```

Open <http://127.0.0.1:8787/console/> and choose **Set up admin**. Use
`gyrcora-data/admin.token` once to set a password for `admin`. Sign in with your
username and password after that. Choose **Providers → Add provider**, select the
vendor, fill in the connection and credential fields, and map your models.
The console also supports Simplified
Chinese, Traditional Chinese and Russian.

The container starts with Docker Compose.

```sh
docker compose -f deploy/compose.yaml up --build
```

## Documentation

- [Desktop application](crates/app/README.md)
- [Console and API generation](console/README.md)
- [Channel catalog](crates/gyrcora-channel/README.md)
- [Server settings and providers](crates/cli/README.md)
- [Migration from v4](crates/cli/migration.md)
- [Packages, desktop installers and container images](distribution/README.md)

## License

[AGPL-3.0-or-later](LICENSE)
