#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MSI="${1:?MSI path required}"
OUT="$(dirname "$MSI")"
command -v jq >/dev/null
SHA="$(shasum -a 256 "$MSI" | awk '{print $1}')"
BUILD="$(jq -er .build "$ROOT/service-build.json")"
cp "$ROOT/installer/Install-FeilingService.ps1" "$ROOT/installer/Install-Service.cmd" "$OUT/"
jq -n --arg msi "$(basename "$MSI")" --arg sha256 "$SHA" --arg build "$BUILD" \
  '{msi:$msi,sha256:$sha256,build:$build}' > "$OUT/service-installer.json"
(cd "$OUT" && zip -q -j feiling-service-setup-test.zip "$(basename "$MSI")" Install-FeilingService.ps1 Install-Service.cmd service-installer.json)
shasum -a 256 "$OUT/feiling-service-setup-test.zip"
