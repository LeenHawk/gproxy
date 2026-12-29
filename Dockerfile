FROM docker.io/library/node:26.11.1-trixie-slim AS console
WORKDIR /source/console
COPY console/package.json console/pnpm-lock.yaml ./
# Node 26 no longer ships corepack; packageManager reads "pnpm@VERSION".
RUN npm install --global "$(node -p 'require("./package.json").packageManager')" \
    && pnpm install --frozen-lockfile
COPY console/ ./
RUN pnpm build

FROM docker.io/library/golang:1.27.1-trixie AS go

# rustup installs the nightly named in rust-toolchain.toml.
FROM docker.io/library/rust:1.100.1-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS builder
# Empty builds the headless server.
ARG FEATURES=console
# BoringSSL needs cmake, libclang and, for its symbol prefixes, Go.
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang cmake libclang-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=go /usr/local/go /usr/local/go
ENV PATH="/usr/local/go/bin:${PATH}" \
    CARGO_PROFILE_RELEASE_STRIP=symbols
WORKDIR /source
COPY . .
COPY --from=console /source/console/dist/ console/dist/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/source/target \
    cargo build --locked --release -p cli --features "$FEATURES" --bin gproxy \
    && cp target/release/gproxy /usr/local/bin/gproxy

FROM docker.io/library/debian:trixie-20261005-slim@sha256:a29215f6a35e51e22adffa17f89e9d2ef06214e64a2bad10d765c46aea49f11f
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libstdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -m 0700 -o 65532 -g 65532 /var/lib/gproxy
COPY --from=builder /usr/local/bin/gproxy /usr/local/bin/gproxy

# A gproxy.toml in the volume is picked up from the working directory.
WORKDIR /var/lib/gproxy
VOLUME /var/lib/gproxy
USER 65532:65532
EXPOSE 8787
ENV GPROXY_HOST=0.0.0.0 \
    GPROXY_PORT=8787 \
    GPROXY_DATA_DIR=/var/lib/gproxy
ENTRYPOINT ["/usr/local/bin/gproxy"]
CMD ["serve"]
