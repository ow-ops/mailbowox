# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183

# Build from the repo root: docker build -f apps/app/Dockerfile .

FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS rust

FROM node:26-trixie-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS build
ENV CI=1 EXPO_NO_TELEMETRY=1 \
    CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=rust /usr/local/rustup /usr/local/rustup
# ring compiles C for wasm32, which needs clang.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang gcc libc6-dev && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown \
    && corepack enable
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
# The CLI has to be the version of the wasm-bindgen crate the core is built with.
RUN cargo install --locked wasm-bindgen-cli \
      --version "$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')"
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY apps/app/package.json apps/app/
COPY packages/core-native/package.json packages/core-native/
RUN pnpm install --frozen-lockfile
COPY crates ./crates
COPY packages ./packages
COPY apps ./apps
RUN cd packages/core-native && CC_wasm32_unknown_unknown=clang pnpm ubrn:web
ARG EXPO_PUBLIC_SENTRY_DSN=
ARG EXPO_PUBLIC_RELAY_URL=
ARG EXPO_PUBLIC_GATEWAY_URL=
RUN cd apps/app && EXPO_PUBLIC_SENTRY_DSN=$EXPO_PUBLIC_SENTRY_DSN EXPO_PUBLIC_RELAY_URL=$EXPO_PUBLIC_RELAY_URL EXPO_PUBLIC_GATEWAY_URL=$EXPO_PUBLIC_GATEWAY_URL pnpm exec expo export -p web

FROM caddy:2.11-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0 AS caddy

FROM alpine:3.25@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc
RUN adduser -D -u 10001 -h /nonexistent -s /sbin/nologin app
COPY --from=caddy /usr/bin/caddy /usr/bin/caddy
COPY apps/app/Caddyfile /etc/caddy/Caddyfile
COPY --from=build /src/apps/app/dist /srv
ENV XDG_DATA_HOME=/tmp XDG_CONFIG_HOME=/tmp
USER 10001
EXPOSE 8080
HEALTHCHECK CMD wget -qO- http://127.0.0.1:8080/healthz || exit 1
ENTRYPOINT ["caddy", "run", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"]
