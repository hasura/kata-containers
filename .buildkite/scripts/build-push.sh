#!/usr/bin/env bash
# Build + push ONE architecture's kata-deploy image (the arch is the agent's
# native arch — the matrix runs this on the amd64 and arm64 queues). The
# per-arch images are then combined into a multi-arch manifest by
# stitch-manifest.sh.
#
# Versioning mirrors promptql-cloud's compute-version.sh:
#   vYYYY.M.D-build.<commits-today>.g<short-sha>   (UTC, no leading zeros)
# Auth + AR mirror control-plane-images.sh: the gcp-workload-identity-federation
# Buildkite plugin sets up gcloud creds, docker-credential-gcr lets docker push
# to us-docker.pkg.dev/hasura-ddn/promptql. No static keys.
set -euo pipefail

case "$(uname -m)" in
  x86_64)  ARCH=amd64 ;;
  aarch64) ARCH=arm64 ;;
  *) echo "unsupported arch $(uname -m)"; exit 1 ;;
esac

Y=$(TZ=UTC date +"%Y")
M=$(TZ=UTC date +"%m" | sed 's/^0//')
D=$(TZ=UTC date +"%d" | sed 's/^0//')
ORDER=$(git rev-list --count --since="${Y}-${M}-${D}T00:00:00" HEAD)
SHA=$(git log -1 '--format=format:%h' --abbrev=7)
VERSION="v${Y}.${M}.${D}-build.${ORDER}.g${SHA}"

REGISTRY="${REGISTRY:-us-docker.pkg.dev}"
REPO="${REPO:-hasura-ddn/promptql/kata-deploy}"
KATA_DEPLOY_BASE="${KATA_DEPLOY_BASE:-us-docker.pkg.dev/hasura-ddn/promptql/kata-deploy-base:3.32.0}"
IMAGE="${REGISTRY}/${REPO}:${VERSION}-${ARCH}"   # per-arch tag; stitched later

echo "--- :package: ${ARCH} version=${VERSION} image=${IMAGE}"
command -v buildkite-agent >/dev/null 2>&1 && buildkite-agent meta-data set "release-version" "${VERSION}" || true

echo "--- :docker: auth via workload identity (gcloud token -> docker login; portable, no docker-credential-gcr needed)"
gcloud auth print-access-token | docker login -u oauth2accesstoken --password-stdin "${REGISTRY}"

echo "--- :inbox_tray: pre-pull base (retry transient registry errors, e.g. quay.io 502)"
for i in $(seq 1 8); do
  if docker pull "${KATA_DEPLOY_BASE}"; then
    break
  fi
  echo "base pull failed (try ${i}), retrying..."
  sleep 6
done

echo "--- :hammer: build ${IMAGE} (native ${ARCH})"
docker build \
  -f tools/packaging/kata-deploy/promptql/Dockerfile \
  --build-arg KATA_DEPLOY_BASE="${KATA_DEPLOY_BASE}" \
  -t "${IMAGE}" \
  .

echo "--- :rocket: push ${IMAGE}"
docker push "${IMAGE}"
echo "pushed ${IMAGE}"
