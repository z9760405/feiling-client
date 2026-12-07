#!/bin/bash
# macOS 客戶端打包腳本
# 用於自動更新系統的 .app 打包
#
# 使用方式:
#   ./build-macos.sh [版本號] [API_URL]
#
# 範例:
#   ./build-macos.sh 0.1.0                           # 使用預設 API URL
#   ./build-macos.sh 0.1.0 https://api.example.com   # 自訂 API URL

VERSION="${1:-0.1.0}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
API_URL="${2:-}"
DX_BIN="${DX_BIN:-dx}"
INFO_PLIST="assets/macos/Info.plist"

echo "====================================="
echo "  macOS 客戶端打包工具"
echo "  版本: $VERSION"
if [ -n "$API_URL" ]; then
    echo "  API URL: $API_URL"
    export API_BASE_URL="$API_URL"
else
    echo "  API URL: (使用預設值)"
fi
echo "====================================="
echo ""

# 0. 更新 Cargo.toml 中的版本號
echo "[0/6] 更新版本號到 Cargo.toml..."
if [[ "$OSTYPE" == "darwin"* ]]; then
    sed -i '' "s/^version = \".*\"/version = \"$VERSION\"/" Cargo.toml
else
    sed -i "s/^version = \".*\"/version = \"$VERSION\"/" Cargo.toml
fi
echo "✓ 版本號已更新為 $VERSION"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$INFO_PLIST"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$INFO_PLIST"
echo "✓ macOS bundle 版本已同步為 $VERSION"

# 1. 編譯 updater
echo "[1/6] 編譯 updater 更新程式..."
cd updater
cargo build --release
if [ $? -ne 0 ]; then
    echo "updater 編譯失敗！"
    exit 1
fi
cd ..
echo "✓ updater 編譯完成"

# 2. 使用 dx bundle 編譯主程式
echo "[2/6] 編譯 macOS Bundle..."
"$DX_BIN" bundle --platform desktop --release
if [ $? -ne 0 ]; then
    echo "主程式編譯失敗！"
    exit 1
fi
echo "✓ 主程式編譯完成"

# 3. 找到編譯產物
APP_PATH="target/dx/FeilingClient/bundle/macos/bundle/macos/FeilingClient.app"
if [ ! -d "$APP_PATH" ]; then
    echo "找不到 .app 檔案: $APP_PATH"
    echo "嘗試尋找其他可能的路徑..."
    
    # 嘗試其他可能的路徑
    ALT_PATHS=(
        "target/release/bundle/macos/FeilingClient.app"
        "target/dx/FeilingClient/release/macos/FeilingClient.app"
        "target/dx/FeilingClient/macos/FeilingClient.app"
    )
    
    for path in "${ALT_PATHS[@]}"; do
        if [ -d "$path" ]; then
            APP_PATH="$path"
            echo "找到編譯產物: $APP_PATH"
            break
        fi
    done
    
    if [ ! -d "$APP_PATH" ]; then
        echo "錯誤: 無法找到 .app 檔案"
        echo "請檢查 dx bundle 是否成功"
        exit 1
    fi
fi

# 4. 將 updater 複製到 .app bundle
echo "[3/6] 將 updater 加入 bundle..."
UPDATER_DEST="$APP_PATH/Contents/MacOS/"
cp updater/target/release/updater "$UPDATER_DEST"
chmod +x "$UPDATER_DEST/updater"
case "$(uname -m)" in arm64) NDT_ARCH=arm64;; x86_64) NDT_ARCH=amd64;; *) exit 1;; esac
bash "$SCRIPT_DIR/build-network-helper.sh" darwin "$NDT_ARCH" || exit 1
cp "$SCRIPT_DIR/target/network-helper/darwin-$NDT_ARCH/ndt7-client" "$UPDATER_DEST/ndt7-client" || exit 1
mkdir -p "$APP_PATH/Contents/Resources" || exit 1
cp "$SCRIPT_DIR/target/network-helper/darwin-$NDT_ARCH/ndt7-LICENSE.txt" "$APP_PATH/Contents/Resources/ndt7-LICENSE.txt" || exit 1
rm -f "$UPDATER_DEST/ndt7-LICENSE.txt"
mkdir -p "$APP_PATH/Contents/Resources/assets" || exit 1
for asset in favicon.ico feiling_logo.png line_offical_qrcode.png; do
    cp "$SCRIPT_DIR/assets/$asset" "$APP_PATH/Contents/Resources/assets/$asset" || exit 1
done
echo "✓ updater 已加入 bundle"

# 4.5 進行臨時簽名（ad-hoc signing）
echo "[3.5/6] 進行應用程式簽名..."
# 使用 ad-hoc 簽名（不需要開發者證書）
codesign --force --deep --sign - "$APP_PATH"
codesign --verify --deep --strict "$APP_PATH" || exit 1
if [ $? -eq 0 ]; then
    echo "✓ 應用程式已簽名"
    # 移除隔離屬性（如果存在）
    xattr -cr "$APP_PATH" 2>/dev/null || true
    echo "✓ 已移除隔離屬性"
else
    echo "⚠️  簽名失敗，但繼續打包..."
    echo "提示：使用者可能需要在「系統偏好設定 > 安全性與隱私」中允許執行"
fi

# 5. 建立打包目錄並壓縮
echo "[4/6] 建立 tar.gz 壓縮包..."
PACKAGE_DIR="target/package-macos"
mkdir -p "$PACKAGE_DIR"

# 取得 .app 的目錄名
APP_DIR=$(dirname "$APP_PATH")
APP_NAME=$(basename "$APP_PATH")

cd "$APP_DIR"
TAR_NAME="feiling-client-$VERSION-macos.tar.gz"
TAR_PATH="$(pwd)/../../$TAR_NAME"

# 複製安裝說明到打包目錄
SCRIPT_DIR="$( cd "$( dirname "${BASH_SOURCE[0]}" )" && pwd )"
if [ -f "$SCRIPT_DIR/INSTALL_MACOS.md" ]; then
    cp "$SCRIPT_DIR/INSTALL_MACOS.md" .
fi

# 打包 .app 和安裝說明
if [ -f "INSTALL_MACOS.md" ]; then
    COPYFILE_DISABLE=1 tar -czf "$TAR_PATH" "$APP_NAME" "INSTALL_MACOS.md"
    echo "✓ 已包含安裝說明"
    # 清理臨時檔案
    rm -f INSTALL_MACOS.md
else
    COPYFILE_DISABLE=1 tar -czf "$TAR_PATH" "$APP_NAME"
fi

cd - > /dev/null

# 移動到 target 目錄
mv "$TAR_PATH" "target/$TAR_NAME" 2>/dev/null || true
echo "✓ 壓縮包已建立: target/$TAR_NAME"

# 6. 計算 SHA256
echo "[5/6] 計算 SHA256 校驗碼..."
HASH=$(shasum -a 256 "target/$TAR_NAME" | awk '{print $1}')
FILE_SIZE=$(stat -f%z "target/$TAR_NAME")
FILE_SIZE_MB=$(echo "scale=2; $FILE_SIZE / 1024 / 1024" | bc)

echo ""
echo "====================================="
echo "  打包完成！"
echo "====================================="
echo ""
echo "檔案位置: target/$TAR_NAME"
echo "檔案大小: ${FILE_SIZE_MB} MB ($FILE_SIZE bytes)"
echo "SHA256:   $HASH"
echo ""
echo "請將此檔案上傳到後端管理介面進行版本發布"
echo ""
echo "📝 安裝說明（給最終用戶）："
echo "  這個腳本只做 ad-hoc 簽名，沒有經過 Apple 公證，macOS 會擋下第一次開啟。"
echo "  處理方式見壓縮檔內的 INSTALL_MACOS.md；請勿關閉整個 Gatekeeper。"
echo "  要讓使用者不需要額外步驟，請改用 build-macos-signed.sh（Developer ID 簽名與公證）。"
echo ""

# 7. 儲存打包資訊
echo "[6/6] 儲存打包資訊..."
INFO_FILE="target/package-info-macos.txt"
cat > "$INFO_FILE" << EOF
macOS 客戶端打包資訊
版本: $VERSION
檔案: $TAR_NAME
大小: $FILE_SIZE bytes (${FILE_SIZE_MB} MB)
SHA256: $HASH
建立時間: $(date "+%Y-%m-%d %H:%M:%S")
updater 版本: $(updater/target/release/updater --version 2>/dev/null || echo "0.1.0")
EOF

echo "打包資訊已儲存至: $INFO_FILE"
echo ""
echo "⚠️  注意: Cargo.toml 已更新為版本 $VERSION"
echo "    請確認此更改並提交到版本控制"
