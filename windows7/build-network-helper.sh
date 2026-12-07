#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
REVISION=1f6adcf81a3f29cae933a2e317e86e24826e2900
SOURCE="${TMPDIR:-/tmp}/feiling-ndt7-${REVISION}"
OS="${1:?GOOS required}"
ARCH="${2:?GOARCH required}"
case "$OS/$ARCH" in windows/amd64|darwin/arm64|darwin/amd64) ;; *) exit 2;; esac
if [[ ! -d "$SOURCE/.git" ]]; then
  git clone https://github.com/m-lab/ndt7-client-go.git "$SOURCE"
fi
git -C "$SOURCE" checkout --detach "$REVISION"
[[ "$(git -C "$SOURCE" rev-parse HEAD)" == "$REVISION" ]]
OUTPUT="$ROOT/target/network-helper/$OS-$ARCH"
mkdir -p "$OUTPUT"
NAME=ndt7-client
[[ "$OS" != windows ]] || NAME=ndt7-client.exe
(cd "$SOURCE" && env CGO_ENABLED=0 GOOS="$OS" GOARCH="$ARCH" go build -mod=readonly -trimpath -o "$OUTPUT/$NAME" ./cmd/ndt7-client)
cp "$SOURCE/LICENSE" "$OUTPUT/ndt7-LICENSE.txt"
shasum -a 256 "$OUTPUT/$NAME"
