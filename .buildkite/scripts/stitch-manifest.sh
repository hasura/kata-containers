#!/usr/bin/env bash
# Combine the per-arch kata-deploy images (pushed by build-push.sh on the amd64
# and arm64 queues) into a single multi-arch manifest. The version is read from
# Buildkite meta-data (set by the build-push leg) so it matches the per-arch
# tags exactly — recomputing it here risked a UTC-midnight skew if the build and
# stitch steps straddled midnight.
set -euo pipefail

VERSION="$(buildkite-agent meta-data get release-version)"

REGISTRY="${REGISTRY:-us-docker.pkg.dev}"
REPO="${REPO:-hasura-ddn/promptql/kata-deploy}"
TARGET="${REGISTRY}/${REPO}:${VERSION}"

echo "--- :docker: auth via workload identity (gcloud token -> docker login; portable, no docker-credential-gcr needed)"
gcloud auth print-access-token | docker login -u oauth2accesstoken --password-stdin "${REGISTRY}"

echo "--- :link: stitch multi-arch manifest ${TARGET}  (= ${VERSION}-amd64 + ${VERSION}-arm64)"
docker buildx imagetools create -t "${TARGET}" \
  "${REGISTRY}/${REPO}:${VERSION}-amd64" \
  "${REGISTRY}/${REPO}:${VERSION}-arm64"

echo "--- :mag: resulting manifest"
docker buildx imagetools inspect "${TARGET}" | grep -iE "Name|Platform"
echo "multi-arch manifest pushed: ${TARGET}"
