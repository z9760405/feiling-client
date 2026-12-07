#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
REVISION=1f6adcf81a3f29cae933a2e317e86e24826e2900
SOURCE="${TMPDIR:-/tmp}/feiling-ndt7-${REVISION}"
OS="${1:?GOOS required}"
ARCH="${2:?GOARCH required}"
case "$OS/$ARCH" in windows/amd64|darwin/arm64|darwin/amd64) ;; *) exit 2;; esac
# The checkout lives in the temp folder, which macOS clears. When the helper built earlier from this same
# revision is still here and its SHA-256 is the one named by the caller, ship that instead of downloading again.
if [[ -n "${FEILING_NETWORK_HELPER_REUSE_SHA256:-}" ]]; then
  KEPT="$ROOT/target/network-helper/$OS-$ARCH/ndt7-client$([[ "$OS" != windows ]] || echo .exe)"
  [[ -f "$KEPT" && -f "$ROOT/target/network-helper/$OS-$ARCH/ndt7-LICENSE.txt" ]] || { echo "No kept network helper to reuse" >&2; exit 1; }
  [[ "$(shasum -a 256 "$KEPT" | cut -d' ' -f1)" == "$FEILING_NETWORK_HELPER_REUSE_SHA256" ]] || { echo "Kept network helper does not match the requested SHA-256" >&2; exit 1; }
  echo "Network helper: reusing the kept build of revision $REVISION"
  shasum -a 256 "$KEPT"
  exit 0
fi
if [[ ! -d "$SOURCE/.git" ]]; then
  git clone https://github.com/m-lab/ndt7-client-go.git "$SOURCE"
fi
git -C "$SOURCE" checkout --detach "$REVISION"
[[ "$(git -C "$SOURCE" rev-parse HEAD)" == "$REVISION" ]]
OUTPUT="$ROOT/target/network-helper/$OS-$ARCH"
mkdir -p "$OUTPUT"
NAME=ndt7-client
[[ "$OS" != windows ]] || NAME=ndt7-client.exe
(cd "$SOURCE" && CGO_ENABLED=0 GOOS="$OS" GOARCH="$ARCH" go build -mod=readonly -trimpath -o "$OUTPUT/$NAME" ./cmd/ndt7-client)
cp "$SOURCE/LICENSE" "$OUTPUT/ndt7-LICENSE.txt"
shasum -a 256 "$OUTPUT/$NAME"
