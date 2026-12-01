# syntax=docker/dockerfile:1
#
# Static (musl) build of realmd into a `scratch` image — a single self-contained binary. Build from
# the repo root: `docker build -f bin/realmd/Dockerfile .` (the builder needs the whole workspace).
#
# The builder is the same musl-cross toolchain `scripts/Dockerfile.static` uses; the BuildKit cache
# mounts (shared, sharing=locked) let realmd and the world server reuse each other's compiled deps.

FROM messense/rust-musl-cross:x86_64-musl AS builder
# The base image's apt `protobuf-compiler` predates 3.15, so it rejects admin.proto's `proto3 optional`
# fields. Install a pinned upstream protoc release instead.
ARG PROTOC_VERSION=29.3
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl unzip ca-certificates \
    && curl -fsSL -o /tmp/protoc.zip \
        "https://github.com/protocolbuffers/protobuf/releases/download/v${PROTOC_VERSION}/protoc-${PROTOC_VERSION}-linux-x86_64.zip" \
    && unzip -o /tmp/protoc.zip -d /usr/local bin/protoc 'include/*' \
    && rm /tmp/protoc.zip \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/src/target,sharing=locked \
    --mount=type=cache,target=/root/.cargo/registry,sharing=locked \
    cargo build --release --target x86_64-unknown-linux-musl -p realmd \
    && cp target/x86_64-unknown-linux-musl/release/realmd /realmd

FROM scratch
COPY --from=builder /realmd /realmd
# The docgen-generated example config, baked in so operators have a real file to read/override. It
# only restates the built-in defaults, so `REALMD_*` env vars still layer on top of it (see compose).
COPY docs/config/realmd.example.toml /etc/omangos/realmd.toml
# JSON logs by default so the container's stdout ships cleanly into Loki/Grafana. Override with
# `LOG_FORMAT=` (empty/any non-`json` value) for the human-readable text format.
ENV LOG_FORMAT=json
# nobody:nogroup — realmd binds 3724 (auth) and 50051 (gRPC, loopback), no privileged ports needed.
USER 65534:65534
EXPOSE 3724
ENTRYPOINT ["/realmd", "--config", "/etc/omangos/realmd.toml"]
