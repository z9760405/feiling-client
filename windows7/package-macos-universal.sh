#!/usr/bin/env bash
# Assemble a separate candidate; never overwrite verified single-arch artifacts.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
VERSION=0.7.25
BASE="$ROOT/target/feiling-client-$VERSION-macos.tar.gz"
OUT="${FEILING_MACOS_UNIVERSAL_OUT_DIR:-$ROOT/target/universal-$VERSION}"
test "$(shasum -a 256 "$BASE" | awk '{print $1}')" = 92c733afbe41d15f04b15b519eb5347599671ff3316689176e8ed7f69904d462
test ! -e "$OUT"
# The default development endpoint is localhost. Never consume an arbitrary
# previously built executable in a production candidate. The archive is an
# assets/helper template, not a source for either main executable slice.
(cd "$ROOT" && API_BASE_URL=https://eis.feiling.com.tw cargo build --release --locked --target aarch64-apple-darwin --bin FeilingClient)
(cd "$ROOT" && API_BASE_URL=https://eis.feiling.com.tw cargo build --release --locked --target x86_64-apple-darwin --bin FeilingClient)
bash "$ROOT/build-network-helper.sh" darwin amd64
test -x "$ROOT/target/x86_64-apple-darwin/release/FeilingClient"
test -x "$ROOT/target/x86_64-apple-darwin/release/updater"
test -x "$ROOT/target/network-helper/darwin-amd64/ndt7-client"
mkdir -p "$OUT/staging"
tar -xzf "$BASE" -C "$OUT/staging"
APP="$OUT/staging/FeilingClient.app"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")" = "$VERSION"
for name in FeilingClient updater ndt7-client; do
  arm="$APP/Contents/MacOS/$name"
  destination="$arm"
  intel="$ROOT/target/x86_64-apple-darwin/release/$name"
  if [ "$name" = ndt7-client ]; then
    intel="$ROOT/target/network-helper/darwin-amd64/ndt7-client"
  else
    arm="$ROOT/target/aarch64-apple-darwin/release/$name"
  fi
  lipo "$arm" -verify_arch arm64
  lipo "$intel" -verify_arch x86_64
  lipo -create "$arm" "$intel" -output "$destination.universal"
  mv "$destination.universal" "$destination"
  chmod 755 "$destination"
done
# Reject any overlooked single-architecture executable/framework in the bundle.
while IFS= read -r -d '' binary; do
  if file -b "$binary" | grep -q 'Mach-O'; then
    lipo "$binary" -verify_arch arm64 x86_64
  fi
done < <(find "$APP" -type f -print0)
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"
for name in FeilingClient updater ndt7-client; do
  lipo "$APP/Contents/MacOS/$name" -verify_arch arm64 x86_64
done
COPYFILE_DISABLE=1 tar -czf "$OUT/feiling-client-$VERSION-macos.tar.gz" -C "$OUT/staging" FeilingClient.app
ln -s /Applications "$OUT/staging/Applications"
hdiutil create -volname FeilingClient -srcfolder "$OUT/staging" -format UDZO "$OUT/feiling-client-$VERSION-macos.dmg"
shasum -a 256 "$OUT/feiling-client-$VERSION-macos.tar.gz" "$OUT/feiling-client-$VERSION-macos.dmg"
printf 'Universal candidate only; runtime/updater acceptance and publication still required.\n'
