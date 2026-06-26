# syntax=docker/dockerfile:1.7
#
# Option B — self-contained multi-stage build of the custom "promptql-clh"
# kata-deploy image. Compiles our TWO deltas straight from the kata-containers
# fork — the runtime-rs shim, and (arm64 only) the kata-agent baked into the
# guest rootfs — then assembles a SLIM final image: a fresh distroless base with
# ONLY the clh-runtime-rs component tarballs (we no longer `FROM base`, which would
# inherit every runtime class's tarballs — see the final stage for why).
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
#
# kata-deploy 3.32.0 layout: components ship as per-runtime
# `kata-static-<name>.tar.zst` tarballs under /opt/kata-artifacts/tarballs/
# (a `shim-components.json` manifest maps each runtime class -> its tarballs; the
# installer extracts only the enabled set on the node). Our `clh-runtime-rs`
# class pulls `shim-v2-rust` + `rootfs-image`, so we inject our deltas INTO those
# tarballs (extract -> overlay -> repack) rather than dropping loose files.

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

# ===== stage: repack — inject our deltas into the 3.32.0 component tarballs ===
# Pull the three tarballs the clh-runtime-rs install extracts, overlay our built
# artifacts inside them, and repack. (Pre-3.32 we dropped loose files; 3.32 ships
# everything as kata-static-*.tar.zst under /opt/kata-artifacts/tarballs/.)
#
# arm64 guest-agent injection: kata-ubuntu-noble.image is a PARTITIONED disk image
# (DOS table) — the ext4 lives in a partition, so debugfs/e2fsck run on the
# partition: dd it out at its offset, patch in-place (buildkit can't loop-mount),
# splice back (conv=notrunc keeps the table). rm-then-write is space-neutral.
FROM debian:bookworm-slim AS repack
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends e2fsprogs fdisk zstd && rm -rf /var/lib/apt/lists/*
WORKDIR /repack
COPY --from=base /opt/kata-artifacts/tarballs/kata-static-shim-v2-rust.tar.zst .
COPY --from=base /opt/kata-artifacts/tarballs/kata-static-rootfs-image.tar.zst .
COPY --from=base /opt/kata-artifacts/tarballs/kata-deploy-static-kata-deploy-binary.tar.zst .
COPY --from=shim /out/containerd-shim-kata-clh-runtime-rs-v2 /art/shim
COPY --from=config /out/configuration-clh-runtime-rs.toml /art/configuration-clh-runtime-rs.toml
COPY --from=agent /out/ /art/agent/
COPY --from=installer /out/kata-deploy /art/kata-deploy
# `sfdisk | awk` would SIGPIPE-fail under pipefail; set -eux suffices
# hadolint ignore=DL4006
RUN set -eux; mkdir -p /out/tarballs /work; \
    # shim-v2-rust: patched shim at the GENERIC runtime_path name (what kata-deploy
    # points runtime_path at; see the install note below) + the per-runtime name
    # (PATH lookup), plus the clh-runtime-rs config the release omits.
    mkdir -p x_shim; tar --zstd -xf kata-static-shim-v2-rust.tar.zst -C x_shim; \
    install -m0755 /art/shim x_shim/opt/kata/runtime-rs/bin/containerd-shim-kata-v2; \
    install -m0755 /art/shim x_shim/opt/kata/runtime-rs/bin/containerd-shim-kata-clh-runtime-rs-v2; \
    install -m0644 /art/configuration-clh-runtime-rs.toml \
      x_shim/opt/kata/share/defaults/kata-containers/runtime-rs/configuration-clh-runtime-rs.toml; \
    tar --zstd --owner=0 --group=0 --numeric-owner -cf /out/tarballs/kata-static-shim-v2-rust.tar.zst -C x_shim .; \
    # kata-deploy binary tarball: patched installer (io.promptql.* in the containerd
    # pod_annotations passlist). The loose /usr/bin/kata-deploy entrypoint is
    # overlaid too in the final stage (3.32 extracts the loose copy from this tarball).
    mkdir -p x_kd; tar --zstd -xf kata-deploy-static-kata-deploy-binary.tar.zst -C x_kd; \
    install -m0755 /art/kata-deploy x_kd/usr/bin/kata-deploy; \
    tar --zstd --owner=0 --group=0 --numeric-owner -cf /out/tarballs/kata-deploy-static-kata-deploy-binary.tar.zst -C x_kd .; \
    # rootfs-image: arm64 injects the patched agent into the guest image's ext4
    # partition via debugfs; other arches pass the tarball through byte-for-byte
    # (the agent patch is inert on amd64 where hot-plug works).
    if [ "$TARGETARCH" = "arm64" ] && [ -f /art/agent/kata-agent ]; then \
      mkdir -p x_img; tar --zstd -xf kata-static-rootfs-image.tar.zst -C x_img; \
      IMG=x_img/opt/kata/share/kata-containers/kata-ubuntu-noble.image; \
      SEL="$(sfdisk -d "$IMG" | awk -F'[ ,=]+' '\
        /start/ { s=""; z=""; \
          for(i=1;i<=NF;i++){ if($i=="start")s=$(i+1); if($i=="size")z=$(i+1) } \
          if(s!="" && z+0>max+0){ max=z+0; S=s; Z=z } } \
        END{ if(S=="")exit 1; print S, Z }')"; \
      START="${SEL% *}"; SECTORS="${SEL#* }"; \
      dd if="$IMG" of=/work/p.img bs=512 skip="$START" count="$SECTORS"; \
      e2fsck -fy /work/p.img || true; \
      printf '%s\n' \
        'rm /usr/bin/kata-agent' \
        'write /art/agent/kata-agent /usr/bin/kata-agent' \
        'sif /usr/bin/kata-agent mode 0100755' \
        | debugfs -w -f /dev/stdin /work/p.img; \
      e2fsck -fy /work/p.img || true; \
      dd if=/work/p.img of="$IMG" bs=512 seek="$START" count="$SECTORS" conv=notrunc; \
      tar --zstd --sparse --owner=0 --group=0 --numeric-owner -cf /out/tarballs/kata-static-rootfs-image.tar.zst -C x_img .; \
    else \
      cp kata-static-rootfs-image.tar.zst /out/tarballs/kata-static-rootfs-image.tar.zst; \
    fi

# ===== final: build a SLIM image from scratch — distroless + ONLY clh-runtime-rs =
# We do NOT `FROM base`. The upstream kata-deploy image ships EVERY runtime class's
# component tarballs in one ~700MB (amd64: ~1.6GB) layer — qemu/snp/tdx, firecracker,
# dragonball, the NVIDIA-GPU rootfs (354MB alone), confidential rootfs/kernels, OVMF,
# the Go shim, etc. We only ever enable the `clh-runtime-rs` class, so inheriting that
# layer is pure dead weight. A `RUN rm` over `FROM base` would NOT shrink the pull
# (Docker layers are additive — the bytes still ship in the inherited layer), so we
# rebuild on the same distroless base upstream uses and COPY in only what the
# clh-runtime-rs install path reads. Keep-list MUST match shim-components.json's
# (trimmed) clh-runtime-rs entry. Omitted on purpose: node-feature-rules (NFD
# disabled) and nydus-snapshotter (chart snapshotter.setup=[]).
#
# distroless does not publish pinned tags (see upstream Dockerfile); :latest is intended.
# hadolint ignore=DL3007
FROM gcr.io/distroless/static-debian13:latest
ARG DESTINATION=/opt/kata-artifacts

# Installer scaffolding the entrypoint needs at runtime: nsenter (musl) + its loader,
# and the component manifest. The kata-deploy binary itself is fully-static musl.
COPY --from=base /usr/bin/nsenter /usr/bin/nsenter
COPY --from=base /lib/ /lib/
COPY --from=base /lib64/ /lib64/
# From the build context (our fork), NOT base — base carries the upstream UNTRIMMED
# manifest, which would make the installer extract nydus/kernel-debug/rootfs-initrd
# tarballs we deliberately dropped, and fail. This is the trimmed clh-runtime-rs entry.
COPY tools/packaging/kata-deploy/shim-components.json ${DESTINATION}/shim-components.json

# Components clh-runtime-rs extracts that we DON'T patch — passthrough from base.
COPY --from=base ${DESTINATION}/tarballs/kata-static-cloud-hypervisor.tar.zst ${DESTINATION}/tarballs/
COPY --from=base ${DESTINATION}/tarballs/kata-static-virtiofsd.tar.zst        ${DESTINATION}/tarballs/
COPY --from=base ${DESTINATION}/tarballs/kata-static-kernel.tar.zst           ${DESTINATION}/tarballs/

# The three we patched in the repack stage.
#
# The kata-deploy installer sets runtime_path for every rust shim to
# runtime-rs/bin/containerd-shim-kata-v2 (utils::get_kata_containers_runtime_path
# returns the generic name unconditionally). So our patched shim MUST land at that
# path inside the shim-v2-rust tarball, or containerd execs the stock upstream shim
# — which boots a VM fine but has none of the io.promptql.* / node-agent
# integration, so the rootfs override + runner device never happen. The repack
# installs to the generic name AND keeps the per-runtime name for PATH resolution,
# and adds the clh-runtime-rs config at the top-level runtime-rs path (where
# kata-deploy's setup_runtime_directory / install_custom_runtime_configs reads it).
COPY --from=repack /out/tarballs/kata-static-shim-v2-rust.tar.zst              ${DESTINATION}/tarballs/
COPY --from=repack /out/tarballs/kata-static-rootfs-image.tar.zst             ${DESTINATION}/tarballs/
COPY --from=repack /out/tarballs/kata-deploy-static-kata-deploy-binary.tar.zst ${DESTINATION}/tarballs/

# Our patched installer (io.promptql.* in the containerd pod_annotations passlist) as
# the loose entrypoint — 3.32 also extracts it from the binary tarball above.
COPY --from=installer /out/kata-deploy /usr/bin/kata-deploy

ENTRYPOINT ["/usr/bin/kata-deploy"]
