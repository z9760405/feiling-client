#!/usr/bin/env bash
# Assemble a separate candidate; never overwrite verified single-arch artifacts.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
VERSION="$(cargo metadata --no-deps --format-version 1 --manifest-path "$ROOT/Cargo.toml" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(next(p["version"] for p in d["packages"] if any(t["name"] == "FeilingClient" for t in p["targets"])))')"
BASE="${FEILING_MACOS_ASSET_TEMPLATE:-$ROOT/target/feiling-client-0.7.25-macos.tar.gz}"
OUT="${FEILING_MACOS_UNIVERSAL_OUT_DIR:-$ROOT/target/universal-$VERSION}"
test "$(shasum -a 256 "$BASE" | awk '{print $1}')" = 92c733afbe41d15f04b15b519eb5347599671ff3316689176e8ed7f69904d462
test ! -e "$OUT"
# The default development endpoint is localhost. Never consume an arbitrary
# previously built executable in a production candidate. The archive is an
# assets/helper template, not a source for either main executable slice.
(cd "$ROOT" && API_BASE_URL=https://eis.feiling.com.tw cargo build --release --locked --target aarch64-apple-darwin --bin FeilingClient)
(cd "$ROOT" && API_BASE_URL=https://eis.feiling.com.tw cargo build --release --locked --target x86_64-apple-darwin --bin FeilingClient)
for arch in aarch64 x86_64; do
  cargo build --release --locked --manifest-path "$ROOT/updater/Cargo.toml" --target "$arch-apple-darwin" --bin updater
done
bash "$ROOT/build-network-helper.sh" darwin arm64
bash "$ROOT/build-network-helper.sh" darwin amd64
test -x "$ROOT/target/x86_64-apple-darwin/release/FeilingClient"
test -x "$ROOT/updater/target/x86_64-apple-darwin/release/updater"
test -x "$ROOT/target/network-helper/darwin-amd64/ndt7-client"
mkdir -p "$OUT/staging"
tar -xzf "$BASE" -C "$OUT/staging"
APP="$OUT/staging/FeilingClient.app"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")" = 0.7.25
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$APP/Contents/Info.plist"
for name in FeilingClient updater ndt7-client; do
  arm="$APP/Contents/MacOS/$name"
  destination="$arm"
  intel="$ROOT/target/x86_64-apple-darwin/release/$name"
  if [ "$name" = ndt7-client ]; then
    arm="$ROOT/target/network-helper/darwin-arm64/ndt7-client"
    intel="$ROOT/target/network-helper/darwin-amd64/ndt7-client"
  elif [ "$name" = updater ]; then
    arm="$ROOT/updater/target/aarch64-apple-darwin/release/updater"
    intel="$ROOT/updater/target/x86_64-apple-darwin/release/updater"
  else
    arm="$ROOT/target/aarch64-apple-darwin/release/$name"
  fi
  lipo "$arm" -verify_arch arm64
  lipo "$intel" -verify_arch x86_64
  lipo -create "$arm" "$intel" -output "$destination.universal"
  mv "$destination.universal" "$destination"
  chmod 755 "$destination"
done
cp "$ROOT/target/network-helper/darwin-amd64/ndt7-LICENSE.txt" "$APP/Contents/Resources/ndt7-LICENSE.txt"
# Reject any overlooked single-architecture executable/framework in the bundle.
while IFS= read -r -d '' binary; do
  if file -b "$binary" | grep -q 'Mach-O'; then
    for arch in arm64 x86_64; do lipo "$binary" -verify_arch "$arch"; done
  fi
done < <(find "$APP" -type f -print0)
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"
for name in FeilingClient updater ndt7-client; do
  for arch in arm64 x86_64; do lipo "$APP/Contents/MacOS/$name" -verify_arch "$arch"; done
done
COPYFILE_DISABLE=1 tar -czf "$OUT/feiling-client-$VERSION-macos.tar.gz" -C "$OUT/staging" FeilingClient.app
ln -s /Applications "$OUT/staging/Applications"
hdiutil create -volname FeilingClient -srcfolder "$OUT/staging" -format UDZO "$OUT/feiling-client-$VERSION-macos.dmg"
shasum -a 256 "$OUT/feiling-client-$VERSION-macos.tar.gz" "$OUT/feiling-client-$VERSION-macos.dmg"
printf 'Universal candidate only; runtime/updater acceptance and publication still required.\n'
