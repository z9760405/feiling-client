#!/usr/bin/env bash
set -euo pipefail

TARGET_TRIPLE="x86_64-pc-windows-gnu"
API_URL="${API_BASE_URL:-https://eis.feiling.com.tw}"
BUILD_ROOT="${FEILING_WINDOWS_BUILD_ROOT:-${TMPDIR:-/tmp}/feiling-windows-build}"
MAIN_TARGET_DIR="${BUILD_ROOT}/main"
UPDATER_TARGET_DIR="${BUILD_ROOT}/updater"
VERSION="${1:-$(sed -n 's/^version = "\([0-9][0-9.]*\)"/\1/p' Cargo.toml | head -1)}"
OUTPUT_DIR="${FEILING_WINDOWS_OUTPUT_DIR:-$(pwd)/target/packages}"
OUTPUT_MSI="${OUTPUT_DIR}/feiling-client-${VERSION}-windows-x64.msi"
OUTPUT_ZIP="${OUTPUT_DIR}/feiling-client-${VERSION}-windows-x64.zip"

if ! command -v "${TARGET_TRIPLE}-gcc" >/dev/null 2>&1 && command -v brew >/dev/null 2>&1; then
  MINGW_PREFIX="$(brew --prefix mingw-w64 2>/dev/null || true)"
  if [[ -n "$MINGW_PREFIX" && -d "$MINGW_PREFIX/toolchain-x86_64/bin" ]]; then
    export PATH="$MINGW_PREFIX/toolchain-x86_64/bin:$PATH"
  fi
fi

case "$BUILD_ROOT" in
  *" "*)
    echo "FEILING_WINDOWS_BUILD_ROOT must not contain spaces: $BUILD_ROOT" >&2
    exit 1
    ;;
esac

if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Version must use MSI-compatible major.minor.patch format: $VERSION" >&2
  exit 1
fi

for tool in cargo x86_64-w64-mingw32-gcc x86_64-w64-mingw32-objdump strings wixl zip; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Missing required tool: $tool" >&2
    exit 1
  fi
done

rustup target add "$TARGET_TRIPLE" >/dev/null
mkdir -p "$MAIN_TARGET_DIR" "$UPDATER_TARGET_DIR" "$OUTPUT_DIR"

echo "Building Windows x64 application..."
CARGO_TARGET_DIR="$MAIN_TARGET_DIR" \
FEILING_UPDATER_TARGET_DIR="$UPDATER_TARGET_DIR" \
API_BASE_URL="$API_URL" \
cargo build --release --target "$TARGET_TRIPLE" --locked

# Read-only status viewer for accounts that cannot use the full program. A separate executable
# because it must not request elevation, which the main program's manifest always does.
echo "Building Windows status viewer..."
CARGO_TARGET_DIR="${BUILD_ROOT}/status" cargo build --release --target "$TARGET_TRIPLE" --locked --manifest-path status-viewer/Cargo.toml
STATUS_EXE="${BUILD_ROOT}/status/${TARGET_TRIPLE}/release/FeilingClientStatus.exe"
if [[ ! -f "$STATUS_EXE" ]]; then
  echo "Status viewer was not produced: $STATUS_EXE" >&2
  exit 1
fi
if ! strings -a "$STATUS_EXE" | grep -F 'level="asInvoker"' >/dev/null || strings -a "$STATUS_EXE" | grep -F 'requireAdministrator' >/dev/null; then
  echo "Status viewer must run without elevation (asInvoker manifest missing)." >&2
  exit 1
fi

APP_EXE="${MAIN_TARGET_DIR}/${TARGET_TRIPLE}/release/FeilingClient.exe"
UPDATER_EXE="${UPDATER_TARGET_DIR}/${TARGET_TRIPLE}/release/updater.exe"
WEBVIEW2_LOADER="$(find "${MAIN_TARGET_DIR}/${TARGET_TRIPLE}/release/build" -path '*/out/x64/WebView2Loader.dll' -type f -print -quit)"

if [[ ! -f "$APP_EXE" || ! -f "$UPDATER_EXE" || ! -f "$WEBVIEW2_LOADER" ]]; then
  echo "Expected Windows executables were not produced." >&2
  echo "App: $APP_EXE" >&2
  echo "Updater: $UPDATER_EXE" >&2
  echo "WebView2 loader: $WEBVIEW2_LOADER" >&2
  exit 1
fi

# Ship the pinned updater.exe, not the one just built: relinking changes its hash even when the
# source is identical, and antivirus allow-lists and false-positive reports follow the hash.
# FEILING_UPDATER_NEW_BASELINE=1 ships the fresh build instead, for when the source has changed.
BASELINE_DIR="${FEILING_UPDATER_BASELINE_DIR:-}"
if [[ -z "$BASELINE_DIR" ]]; then
  SEARCH_DIR="$(pwd)"
  while [[ "$SEARCH_DIR" != "/" && ! -f "$SEARCH_DIR/client-updater-baseline/check.py" ]]; do
    SEARCH_DIR="$(dirname "$SEARCH_DIR")"
  done
  BASELINE_DIR="$SEARCH_DIR/client-updater-baseline"
fi
if [[ "${FEILING_UPDATER_NEW_BASELINE:-0}" == "1" ]]; then
  echo "Updater: shipping the fresh build (FEILING_UPDATER_NEW_BASELINE=1)."
  echo "Updater: after acceptance, replace the files in client-updater-baseline with this build."
elif [[ ! -f "$BASELINE_DIR/check.py" || ! -f "$BASELINE_DIR/windows/updater.exe" ]]; then
  echo "Pinned updater not found (looked in: $BASELINE_DIR)." >&2
  echo "Set FEILING_UPDATER_BASELINE_DIR, or FEILING_UPDATER_NEW_BASELINE=1 to ship the fresh build." >&2
  exit 1
elif ! UPDATER_SOURCE_CHANGES="$(python3 "$BASELINE_DIR/check.py" --source windows .)"; then
  echo "Updater source differs from the pinned baseline, so the pinned updater.exe cannot be reused:" >&2
  echo "$UPDATER_SOURCE_CHANGES" >&2
  echo "Rebuild with FEILING_UPDATER_NEW_BASELINE=1, then update client-updater-baseline." >&2
  exit 1
else
  UPDATER_EXE="$BASELINE_DIR/windows/updater.exe"
  echo "Updater: source unchanged, shipping the pinned updater.exe"
fi
shasum -a 256 "$UPDATER_EXE"

if ! x86_64-w64-mingw32-objdump -h "$APP_EXE" | grep '[.]rsrc' >/dev/null; then
  echo "Windows executable is missing embedded icon/manifest resources." >&2
  exit 1
fi

if ! x86_64-w64-mingw32-objdump -x "$APP_EXE" | grep 'Entry: ID: 0x000010' >/dev/null; then
  echo "Windows executable is missing VERSIONINFO resources." >&2
  exit 1
fi

if ! x86_64-w64-mingw32-strings -el "$APP_EXE" | grep -Fx "${VERSION}.0" >/dev/null; then
  echo "Windows executable VERSIONINFO does not match package version ${VERSION}." >&2
  exit 1
fi

if strings -a "$APP_EXE" | grep 'This should be replaced by dx' >/dev/null; then
  echo "Windows executable contains unresolved Dioxus asset placeholders." >&2
  exit 1
fi

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/feiling-msi-stage.XXXXXX")"
cleanup() {
  rm -rf "$STAGE_DIR"
}
trap cleanup EXIT

mkdir -p "$STAGE_DIR/assets"
cp "$APP_EXE" "$STAGE_DIR/FeilingClient.exe"
cp service-build.json "$STAGE_DIR/service-build.json"
cp "$UPDATER_EXE" "$STAGE_DIR/updater.exe"
cp "$STATUS_EXE" "$STAGE_DIR/FeilingClientStatus.exe"
bash ./build-network-helper.sh windows amd64
cp target/network-helper/windows-amd64/ndt7-client.exe "$STAGE_DIR/ndt7-client.exe"
cp target/network-helper/windows-amd64/ndt7-LICENSE.txt "$STAGE_DIR/ndt7-LICENSE.txt"
cp "$WEBVIEW2_LOADER" "$STAGE_DIR/WebView2Loader.dll"
cp assets/favicon.ico assets/feiling_logo.png assets/line_offical_qrcode.png "$STAGE_DIR/assets/"

# The updater package and MSI use the exact same root layout. The updater
# expects FeilingClient.exe and updater.exe beside each other.
(cd "$STAGE_DIR" && zip -q -r "$OUTPUT_ZIP" .)

echo "Building MSI with wixl..."
set -- --arch x64
if [[ -n "${FEILING_WINDOWS_PRODUCT_CODE:-}" ]]; then
  if [[ ! "$FEILING_WINDOWS_PRODUCT_CODE" =~ ^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$ ]]; then
    echo "Invalid explicit MSI ProductCode" >&2; exit 1
  fi
  set -- "$@" -D "ProductCode=$FEILING_WINDOWS_PRODUCT_CODE"
fi
if [[ "${FEILING_WINDOWS_SERVICE_MSI:-0}" == "1" ]]; then
  command -v msiinfo >/dev/null || { echo "Service MSI verification requires msiinfo" >&2; exit 1; }
  command -v msibuild >/dev/null || { echo "Service MSI transaction sequencing requires msibuild" >&2; exit 1; }
  CARGO_TARGET_DIR="$BUILD_ROOT/msi-actions" cargo build --release --target "$TARGET_TRIPLE" --locked --manifest-path installer/msi-actions/Cargo.toml
  set -- "$@" -D "ServiceMode=1" -D "MigrationDll=$BUILD_ROOT/msi-actions/$TARGET_TRIPLE/release/feiling_msi_actions.dll"
fi
# The privacy dialog: wixl needs its UI extension, and the notice as ASCII-only RTF.
python3 installer/localize-msi.py rtf wix/privacy-notice.zh-TW.txt "$BUILD_ROOT/privacy-notice.rtf"
G_DEBUG=fatal-criticals wixl \
  "$@" \
  --ext ui \
  -D "PrivacyRtf=$BUILD_ROOT/privacy-notice.rtf" \
  -D "Version=$VERSION" \
  -D "StageDir=$STAGE_DIR" \
  -D "IconPath=$(pwd)/icons/icon.ico" \
  -o "$OUTPUT_MSI" \
  wix/main-cross.wxs

if [[ "${FEILING_WINDOWS_SERVICE_MSI:-0}" == "1" ]]; then
  python3 installer/check-msi-transaction.py "$OUTPUT_MSI"
  # wixl drops Secure="yes"; without this a standard user elevating with admin
  # credentials loses the registry-searched build number and is refused as "not Windows 10/11".
  python3 installer/secure-msi-properties.py "$OUTPUT_MSI"
  msiinfo export "$OUTPUT_MSI" ServiceInstall | grep -F 'FeilingClientService' >/dev/null
  msiinfo export "$OUTPUT_MSI" CustomAction | grep -F 'ConfigureServiceRecovery' >/dev/null
  msiinfo export "$OUTPUT_MSI" CustomAction | grep -F 'RemoveDesktopAutostart' >/dev/null
  # wixl's relative sequencing can place deferred actions before the transaction.
  msiinfo export "$OUTPUT_MSI" InstallExecuteSequence | awk -F '\t' '
    { sub(/\r$/, "", $3); seq[$1] = $3 + 0 }
    END {
      if (!(seq["RemoveDesktopAutostart"] > seq["InstallInitialize"] &&
            seq["RemoveDesktopAutostart"] < seq["RemoveFiles"] &&
            seq["SetTaskCommand"] < seq["RemoveDesktopAutostart"] &&
            seq["ConfigureServiceRecovery"] > seq["InstallServices"] &&
            seq["ConfigureServiceRecovery"] < seq["StartServices"])) exit 1
    }'
  # Migration is embedded in this MSI. No outer Setup.exe/CMD/ZIP bootstrapper.
fi

# Chinese dialog text, and the dialog's choice passed on to the elevated half of the install.
python3 installer/localize-msi.py apply "$OUTPUT_MSI"

echo "Windows package created: $OUTPUT_MSI"
shasum -a 256 "$OUTPUT_MSI"
echo "Windows updater package created: $OUTPUT_ZIP"
shasum -a 256 "$OUTPUT_ZIP"
