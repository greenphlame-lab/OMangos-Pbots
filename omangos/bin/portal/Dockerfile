# syntax=docker/dockerfile:1
#
# Multistage build of the Leptos player portal. The builder runs cargo-leptos (which compiles the SSR
# binary and the WASM/CSS bundle); a slim runtime then serves them. Build from the repo root:
# `docker build -f bin/portal/Dockerfile .` (the builder needs the whole workspace).

FROM rust:1.96-bookworm AS builder
# cargo-leptos and a matching wasm-bindgen-cli (must equal the locked wasm-bindgen) — installed before
# the source COPY so this layer caches across source changes.
RUN rustup target add wasm32-unknown-unknown \
    && cargo install --locked cargo-leptos@0.3.6 \
    && cargo install --locked wasm-bindgen-cli@0.2.125
WORKDIR /src
COPY . .
WORKDIR /src/bin/portal
RUN --mount=type=cache,target=/src/target,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    cargo leptos build --release \
    && cp /src/target/release/portal /portal \
    && cp -r /src/target/site /site

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /portal /app/portal
COPY --from=builder /site /app/site
# LOG_FORMAT=json: JSON logs by default so the container's stdout ships cleanly into Loki/Grafana.
# Override with `LOG_FORMAT=` (empty/any non-`json` value) for the human-readable text format.
ENV RUST_LOG=info \
    LOG_FORMAT=json \
    LEPTOS_SITE_ADDR=0.0.0.0:8080 \
    LEPTOS_SITE_ROOT=site \
    LEPTOS_SITE_PKG_DIR=pkg
EXPOSE 8080
USER 65534:65534
CMD ["/app/portal"]
