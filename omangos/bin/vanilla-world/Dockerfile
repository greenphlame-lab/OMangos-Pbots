# syntax=docker/dockerfile:1
#
# Static (musl) build of the world server into a `scratch` image — a single self-contained binary.
# Build from the repo root, and STAMP THE REVISION:
#
#   docker build -f bin/vanilla-world/Dockerfile \
#     --build-arg GIT_SHA="$(git rev-parse --short=12 HEAD)" .
#
# Without it the binary reports `vanilla-world 0.0.1 (dev)` and warns on every start. The stamp is
# what ties a bug report filed days ago to the code that was running — `realm.uptime.server_build`
# and every `support.bug_report.metadata` snapshot carry it. `.git` is deliberately NOT in the build
# context (see `.dockerignore`), so the revision cannot be derived here; it has to be passed in.
#
# The workspace is FFI-free (ADR 0013: the navigation stack is all-Rust, replacing the vendored C++
# namigator), so the only native code left to static-link is jemalloc's C. The messense musl
# toolchain handles that; nothing here needs a C++ compiler. At runtime the server reads game data
# from `/data` (dbc/maps/nav) — mount it as a volume (see docker-compose.yml).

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
# The revision baked into the binary (see the header). Empty by default, which `crates/shared`'s
# build script renders as `dev`. It is read via `cargo:rerun-if-env-changed`, so changing it
# correctly invalidates the stamp even though the `target` cache mount below survives across builds.
ARG GIT_SHA=
# Extra cargo features for the world binary, space-separated; empty by default (the production
# image). `bot-debug` compiles in the bot-brain capture the inspect service and the `why` whisper
# read: `docker compose build --build-arg CARGO_FEATURES=bot-debug vanilla`.
ARG CARGO_FEATURES=
# `--profile profiling` (identical codegen to release; symbols + line tables kept) + `heap-prof`
# (jemalloc built with `--enable-prof`, inert until `_RJEM_MALLOC_CONF=prof:true` at runtime) +
# forced frame pointers (matches the Justfile profiling recipes; also jemalloc-prof's unwind
# fallback on static musl). Together these make a production core dump symbolizable and let a heap
# profile be enabled by env without a rebuild — the OOM-forensics posture. Perf cost ≈ frame
# pointers only (≲1%); the binary is bigger (unstripped), which a scratch image does not care
# about. Keep the unstripped binary artifact when tagging a release: `jeprof`/`gdb` need the exact
# build to resolve a prod core or dump.
RUN --mount=type=cache,target=/src/target,sharing=locked \
    --mount=type=cache,target=/root/.cargo/registry,sharing=locked \
    OMANGOS_GIT_SHA="${GIT_SHA}" \
    RUSTFLAGS="-Cforce-frame-pointers=yes" \
    cargo build --profile profiling \
      --target x86_64-unknown-linux-musl -p vanilla-world \
      ${CARGO_FEATURES:+--features "$CARGO_FEATURES"} \
    && cp target/x86_64-unknown-linux-musl/profiling/vanilla-world /vanilla-world

FROM scratch
COPY --from=builder /vanilla-world /vanilla-world
# The docgen-generated example config, baked in so operators have a real file to read/override. It
# only restates the built-in defaults, so `WORLD_*` env vars still layer on top of it (see compose).
COPY docs/config/world.example.toml /etc/omangos/world.toml
# JSON logs by default so the container's stdout ships cleanly into Loki/Grafana. Override with
# `LOG_FORMAT=` (empty/any non-`json` value) for the human-readable text format.
ENV LOG_FORMAT=json
# nobody:nogroup — the world server binds 8085 (game) and 50052 (gRPC, loopback); the data volume is
# mounted read-only and must be readable by this UID.
USER 65534:65534
EXPOSE 8085
ENTRYPOINT ["/vanilla-world", "--config", "/etc/omangos/world.toml"]
