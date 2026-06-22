# syntax=docker/dockerfile:1.7
#
# Option B — self-contained multi-stage build of the custom "promptql-clh"
# kata-deploy image. Compiles our TWO deltas straight from the kata-containers
# fork — the runtime-rs shim, and (arm64 only) the kata-agent baked into the
# guest rootfs — then overlays them onto the upstream kata-deploy image.
# No hand-built artifacts, no gather-from-lima, no GitHub-release hosting.
#
# BUILD CONTEXT = this repo's root (it holds the Rust sources). Build from the
# repo root with this Dockerfile (the .buildkite pipeline does exactly this):
#   docker build -f tools/packaging/kata-deploy/promptql/Dockerfile \
#     --build-arg KATA_DEPLOY_BASE=quay.io/kata-containers/kata-deploy:3.32.0 \
#     -t kata-deploy-promptql:dev .
#   (.dockerignore at the repo root skips target/ and .git/.)
# For multi-arch add `docker buildx ... --platform linux/amd64,linux/arm64 --push`.
#
# Build ONE platform per invocation. On an arm64 Mac, arm64 compiles NATIVELY
# (fast). amd64 either builds on a native amd64 box, or is reused from the
# existing amd64 image and stitched into a manifest (build-multiarch.sh stitch).
# Compiling the foreign arch under QEMU works but is slow — that is the cost of
# self-containment vs. the COPY-prebuilt path.
#
# Why a guest-image step at all, and why arm64-only: we patched the kata-agent
# (cold-plug uevent re-trigger + controller-agnostic block matcher). The agent
# ships only by living inside the guest rootfs, so arm64 must repack the image.
# On amd64 the patch is inert (hot-plug works), so amd64 passes the upstream
# guest image through untouched.

# Mirrored into our AR (from quay.io/kata-containers/kata-deploy:3.32.0) so the
# build doesn't depend on quay.io (which has 502'd) and the pull uses our WI auth.
ARG KATA_DEPLOY_BASE=us-docker.pkg.dev/hasura-ddn/promptql/kata-deploy-base:3.32.0
# The fork pins its toolchain via rust-toolchain.toml; rustup honors it on first
# cargo run, so any recent rust base works.
ARG RUST_IMAGE=rust:1-bookworm

# ---- the upstream package we overlay (named so later stages can pull from it)
# tag is carried by the KATA_DEPLOY_BASE arg default
# hadolint ignore=DL3006
FROM ${KATA_DEPLOY_BASE} AS base

# ===== stage: shim (needed on BOTH arches) ===================================
# tag is carried by the RUST_IMAGE arg default
# hadolint ignore=DL3006
FROM ${RUST_IMAGE} AS shim
ARG TARGETARCH
WORKDIR /src
COPY . .
# LTO off + more codegen units keeps the release link's peak memory bounded
# (the LTO link OOM-kills on small agents); CI agents can drop these.
ENV CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
# `find | head` would SIGPIPE-fail under pipefail; set -eux suffices
# hadolint ignore=DL4006
RUN set -eux; \
    apt-get update && apt-get install -y --no-install-recommends \
      pkg-config libssl-dev protobuf-compiler clang make gettext-base && rm -rf /var/lib/apt/lists/*; \
    case "$TARGETARCH" in \
      arm64) T=aarch64-unknown-linux-gnu; KARCH=aarch64 ;; \
      amd64) T=x86_64-unknown-linux-gnu; KARCH=x86_64 ;; \
      *) echo "unsupported TARGETARCH=$TARGETARCH"; exit 1 ;; \
    esac; \
    rustup target add "$T"; \
    # crates/shim/src/config.rs is GENERATED (Makefile GENERATED_CODE) from a
    # .in template — a bare cargo build skips it (E0583 "file not found for
    # module config"). Generate it first (pure sed; PREFIX=/opt/kata so embedded
    # paths match the install layout, ARCH = kata triple-arch).
    make -C src/runtime-rs ARCH="$KARCH" CLHCMD=cloud-hypervisor PREFIX=/opt/kata \
      crates/shim/src/config.rs; \
    cargo build --manifest-path src/runtime-rs/Cargo.toml \
      -p runtime-rs --target "$T" --release --features cloud-hypervisor \
      --target-dir /tmp/rs-target; \
    mkdir -p /out; \
    BIN="$(find /tmp/rs-target -path "*/$T/release/containerd-shim-kata-v2" -type f | head -1)"; \
    test -n "$BIN" || { echo "shim binary not found:"; find /tmp/rs-target -name 'containerd-shim*' -type f; exit 1; }; \
    cp "$BIN" /out/containerd-shim-kata-clh-runtime-rs-v2; \
    echo "shim -> $BIN"

# ===== stage: config (clh-runtime-rs config; both arches) ====================
# The kata-deploy release image omits the clh-runtime-rs config, so we generate it from the
# fork's .toml.in. VERIFIED against the runtime-rs Makefile + the working
# sandbox-kvm config:
#   * target  = `config/configuration-clh-runtime-rs.toml` (a GENERATED_FILES
#     entry, gated behind CLHCMD being set → CLHCMD=cloud-hypervisor).
#   * ARCH    = the kata triple-arch (aarch64/x86_64); the Makefile REJECTS
#     docker's "arm64"/"amd64" (utils.mk arch check).
#   * PREFIX  = /opt/kata — CRITICAL. The Makefile default is /usr, which would
#     generate /usr/bin/cloud-hypervisor etc.; the kata-deploy image installs to
#     /opt/kata, so the paths must match or kata can't find the hypervisor.
# Generation is pure `sed` substitution (no Rust). The only delta vs the
# template defaults is appending agent.hotplug_timeout (firmware="" is already
# the CLH template default — verified).
# tag is carried by the RUST_IMAGE arg default
# hadolint ignore=DL3006
FROM ${RUST_IMAGE} AS config
ARG TARGETARCH
WORKDIR /src
COPY . .
RUN set -eux; \
    apt-get update && apt-get install -y --no-install-recommends make gettext-base && rm -rf /var/lib/apt/lists/*; \
    case "$TARGETARCH" in arm64) KARCH=aarch64 ;; amd64) KARCH=x86_64 ;; *) echo "bad TARGETARCH=$TARGETARCH"; exit 1 ;; esac; \
    make -C src/runtime-rs ARCH="$KARCH" CLHCMD=cloud-hypervisor PREFIX=/opt/kata \
      config/configuration-clh-runtime-rs.toml; \
    mkdir -p /out; cp src/runtime-rs/config/configuration-clh-runtime-rs.toml /out/; \
    grep -q 'agent.hotplug_timeout' /out/configuration-clh-runtime-rs.toml \
      || sed -i 's|^kernel_params = "\(.*\)"|kernel_params = "\1 agent.hotplug_timeout=30"|' \
           /out/configuration-clh-runtime-rs.toml
    # NOTE: enable_annotations (io.promptql.*) and reconnect_timeout_ms are NOT
    # patched here — they're set at the source (Makefile DEFENABLEANNOTATIONS and
    # the .toml.in literal respectively) so the generated config is correct by
    # construction. See the make invocation above + configuration-clh-runtime-rs.toml.in.

# ===== stage: agent (ARM64 ONLY) =============================================
# tag is carried by the RUST_IMAGE arg default
# hadolint ignore=DL3006
FROM ${RUST_IMAGE} AS agent
ARG TARGETARCH
WORKDIR /src
COPY . .
ENV CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
RUN set -eux; mkdir -p /out; \
    if [ "$TARGETARCH" = "arm64" ]; then \
      apt-get update && apt-get install -y --no-install-recommends \
        musl-tools pkg-config libssl-dev protobuf-compiler clang && rm -rf /var/lib/apt/lists/*; \
      rustup target add aarch64-unknown-linux-musl; \
      # version.rs is normally generated by the agent's own build; cargo-direct
      # skips it, so synthesize it (matches the fork's generated constants).
      [ -f src/agent/src/version.rs ] || printf '%s\n' \
        'pub const AGENT_VERSION: &str = "3.32.0";' \
        'pub const API_VERSION: &str = "0.0.1";' \
        'pub const VERSION_COMMIT: &str = "";' > src/agent/src/version.rs; \
      # --target-dir is pinned: a bare --manifest-path build writes to the
      # workspace-root target/, not src/agent/target/, so cp the explicit path.
      cargo build --manifest-path src/agent/Cargo.toml \
        -p kata-agent --target aarch64-unknown-linux-musl --release \
        --target-dir /tmp/agent-target; \
      cp /tmp/agent-target/aarch64-unknown-linux-musl/release/kata-agent /out/kata-agent; \
    fi

# ===== stage: guest image ====================================================
# Take the upstream guest rootfs out of `base`; on arm64 replace /usr/bin/
# kata-agent IN-PLACE using debugfs (writes into the ext4 WITHOUT mounting —
# buildkit can't loop-mount). On amd64 pass it through unchanged.
#
# kata-ubuntu-noble.image is a PARTITIONED disk image (DOS table), so the ext4
# lives inside a partition — debugfs/e2fsck must run on the partition, not the
# whole file. With no loop devices we dd the rootfs partition out at its offset,
# patch it, and splice it back (conv=notrunc keeps the table). rm-then-write of
# the agent is space-neutral, so no grow/resize is needed.
FROM debian:bookworm-slim AS guestimg
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends e2fsprogs fdisk && rm -rf /var/lib/apt/lists/*
COPY --from=base /opt/kata-artifacts/opt/kata/share/kata-containers/kata-ubuntu-noble.image /work/img
COPY --from=agent /out/ /agent/
# `sfdisk | awk` etc. would SIGPIPE-fail under pipefail; set -eux suffices
# hadolint ignore=DL4006
RUN set -eux; \
    if [ "$TARGETARCH" = "arm64" ] && [ -f /agent/kata-agent ]; then \
      # locate the rootfs partition (largest one) start+size, in 512B sectors
      SEL="$(sfdisk -d /work/img | awk -F'[ ,=]+' '\
        /start/ { s=""; z=""; \
          for(i=1;i<=NF;i++){ if($i=="start")s=$(i+1); if($i=="size")z=$(i+1) } \
          if(s!="" && z+0>max+0){ max=z+0; S=s; Z=z } } \
        END{ if(S=="")exit 1; print S, Z }')"; \
      START="${SEL% *}"; SECTORS="${SEL#* }"; \
      dd if=/work/img of=/work/p.img bs=512 skip="$START" count="$SECTORS"; \
      e2fsck -fy /work/p.img || true; \
      printf '%s\n' \
        'rm /usr/bin/kata-agent' \
        'write /agent/kata-agent /usr/bin/kata-agent' \
        'sif /usr/bin/kata-agent mode 0100755' \
        | debugfs -w -f /dev/stdin /work/p.img; \
      e2fsck -fy /work/p.img || true; \
      dd if=/work/p.img of=/work/img bs=512 seek="$START" count="$SECTORS" conv=notrunc; \
    fi; \
    mkdir -p /out; cp /work/img /out/kata-ubuntu-noble.image

# ===== stage: kata-deploy installer binary (BOTH arches) =====================
# The installer (image ENTRYPOINT, /usr/bin/kata-deploy) writes the node's
# containerd runtime config, including a HARDCODED pod_annotations passlist
# (containerd.rs) — no env knob. Our patch adds io.promptql.* so the broker's
# build-id/sandbox-id/peer-endpoint annotations survive containerd -> shim;
# without it containerd strips them and snapshot/restore breaks on fresh nodes.
# Built fully-static musl exactly like upstream (rustls+ring, no openssl), so it
# overlays with no lib deps. Needed on BOTH arches (it's a host binary).
# tag is carried by the RUST_IMAGE arg default
# hadolint ignore=DL3006
FROM ${RUST_IMAGE} AS installer
ARG TARGETARCH
WORKDIR /src
COPY . .
ENV CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
RUN set -eux; \
    apt-get update && apt-get install -y --no-install-recommends \
      musl-tools pkg-config clang && rm -rf /var/lib/apt/lists/*; \
    case "$TARGETARCH" in \
      arm64) T=aarch64-unknown-linux-musl ;; \
      amd64) T=x86_64-unknown-linux-musl ;; \
      *) echo "unsupported TARGETARCH=$TARGETARCH"; exit 1 ;; \
    esac; \
    rustup target add "$T"; \
    cargo build --manifest-path tools/packaging/kata-deploy/binary/Cargo.toml \
      --release --target "$T" --target-dir /tmp/kd-target; \
    mkdir -p /out; cp "/tmp/kd-target/$T/release/kata-deploy" /out/kata-deploy

# ===== final: overlay our deltas onto the upstream package ===================
FROM base
# The kata-deploy installer sets runtime_path for every rust shim to
# runtime-rs/bin/containerd-shim-kata-v2 (utils::get_kata_containers_runtime_path
# returns the generic name unconditionally). So our patched shim MUST land at
# that path, or containerd execs the stock upstream shim — which boots a VM fine
# but has none of the io.promptql.* / node-agent integration, so the rootfs
# override + runner device never happen. Install to the generic name (what
# runtime_path points at) AND keep the per-runtime name for PATH resolution.
COPY --from=shim /out/containerd-shim-kata-clh-runtime-rs-v2 \
     /opt/kata-artifacts/opt/kata/runtime-rs/bin/containerd-shim-kata-v2
COPY --from=shim /out/containerd-shim-kata-clh-runtime-rs-v2 \
     /opt/kata-artifacts/opt/kata/runtime-rs/bin/containerd-shim-kata-clh-runtime-rs-v2
# Ship at the TOP-LEVEL runtime-rs path, exactly like upstream ships every other
# runtime-rs config (configuration-<shim>.toml). kata-deploy's setup_runtime_directory
# then relocates it to runtimes/clh-runtime-rs/ + symlinks the top-level, and the
# custom-runtime config install (install_custom_runtime_configs) reads it from the
# top-level too. Copying it to the per-shim dir instead leaves the top-level empty,
# so on arm64 (upstream omits clh there) the custom-runtime config is never created
# and the shim fails with "load TOML config failed".
COPY --from=config /out/configuration-clh-runtime-rs.toml \
     /opt/kata-artifacts/opt/kata/share/defaults/kata-containers/runtime-rs/configuration-clh-runtime-rs.toml
COPY --from=guestimg /out/kata-ubuntu-noble.image \
     /opt/kata-artifacts/opt/kata/share/kata-containers/kata-ubuntu-noble.image
COPY --from=installer /out/kata-deploy /usr/bin/kata-deploy
