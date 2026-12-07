#!/bin/bash
# 使用 Apple Developer 帳號進行簽名和公證的建置腳本
# 
# 使用前請先設置環境變數：
# export APPLE_DEVELOPER_ID="Developer ID Application: Your Name (TEAMID)"
# export APPLE_ID="your@apple.com"
# export APPLE_TEAM_ID="YOUR_TEAM_ID"
# export APPLE_APP_PASSWORD="xxxx-xxxx-xxxx-xxxx"
#
# 或者在 ~/.zshrc 或 ~/.bash_profile 中設置這些變數

# ========================================
# 配置區（如果未設置環境變數，在此設置）
# ========================================

# 方式一：從環境變數讀取（推薦）
DEVELOPER_ID="${APPLE_DEVELOPER_ID:-}"
APPLE_ID="${APPLE_ID:-}"
TEAM_ID="${APPLE_TEAM_ID:-}"
APP_PASSWORD="${APPLE_APP_PASSWORD:-}"

# 方式二：直接在此設置（不推薦，因為會暴露在版本控制中）
# DEVELOPER_ID="Developer ID Application: Your Name (TEAMID)"
# APPLE_ID="your@apple.com"
# TEAM_ID="YOUR_TEAM_ID"
# APP_PASSWORD="xxxx-xxxx-xxxx-xxxx"

# ========================================

VERSION="${1:-0.1.0}"
API_URL="${2:-}"
DX_BIN="${DX_BIN:-dx}"
INFO_PLIST="assets/macos/Info.plist"

echo "==========================================="
echo "  macOS 客戶端打包工具（含簽名和公證）"
echo "  版本: $VERSION"
echo "==========================================="
echo ""

# 檢查簽名配置
if [ -z "$DEVELOPER_ID" ]; then
    echo "⚠️  未設置 APPLE_DEVELOPER_ID"
    echo "將使用 ad-hoc 簽名（需要用戶手動允許）"
    echo ""
    USE_REAL_SIGNING=false
else
    echo "✓ 將使用 Developer ID 簽名: $DEVELOPER_ID"
    USE_REAL_SIGNING=true
    
    # 檢查公證配置
    if [ -z "$APPLE_ID" ] || [ -z "$TEAM_ID" ] || [ -z "$APP_PASSWORD" ]; then
        echo "⚠️  公證配置不完整，將跳過公證步驟"
        USE_NOTARIZATION=false
    else
        echo "✓ 將進行公證處理"
        USE_NOTARIZATION=true
    fi
fi
echo ""

# 0. 更新版本號
echo "[0/8] 更新版本號到 Cargo.toml..."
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
echo "[1/8] 編譯 updater 更新程式..."
cd updater
cargo build --release
if [ $? -ne 0 ]; then
    echo "updater 編譯失敗！"
    exit 1
fi
cd ..
echo "✓ updater 編譯完成"

# 2. 使用 dx bundle 編譯主程式
echo "[2/8] 編譯 macOS Bundle..."
if [ -n "$API_URL" ]; then
    export API_BASE_URL="$API_URL"
fi
"$DX_BIN" bundle --platform desktop --release
if [ $? -ne 0 ]; then
    echo "主程式編譯失敗！"
    exit 1
fi
echo "✓ 主程式編譯完成"

# 3. 找到編譯產物
echo "[3/8] 尋找編譯產物..."
APP_PATH="target/dx/FeilingClient/bundle/macos/bundle/macos/FeilingClient.app"
if [ ! -d "$APP_PATH" ]; then
    echo "找不到預設路徑，嘗試其他位置..."
    ALT_PATHS=(
        "target/release/bundle/macos/FeilingClient.app"
        "target/dx/FeilingClient/release/macos/FeilingClient.app"
        "target/dx/FeilingClient/macos/FeilingClient.app"
    )
    
    for path in "${ALT_PATHS[@]}"; do
        if [ -d "$path" ]; then
            APP_PATH="$path"
            echo "✓ 找到: $APP_PATH"
            break
        fi
    done
    
    if [ ! -d "$APP_PATH" ]; then
        echo "❌ 找不到 .app 檔案"
        exit 1
    fi
fi
echo "✓ 編譯產物: $APP_PATH"

# 4. 將 updater 複製到 bundle
echo "[4/8] 將 updater 加入 bundle..."
UPDATER_DEST="$APP_PATH/Contents/MacOS/"
cp updater/target/release/updater "$UPDATER_DEST"
chmod +x "$UPDATER_DEST/updater"
case "$(uname -m)" in arm64) NDT_ARCH=arm64;; x86_64) NDT_ARCH=amd64;; *) exit 1;; esac
bash ./build-network-helper.sh darwin "$NDT_ARCH" || exit 1
cp "target/network-helper/darwin-$NDT_ARCH/ndt7-client" "$UPDATER_DEST/ndt7-client" || exit 1
mkdir -p "$APP_PATH/Contents/Resources" || exit 1
cp "target/network-helper/darwin-$NDT_ARCH/ndt7-LICENSE.txt" "$APP_PATH/Contents/Resources/ndt7-LICENSE.txt" || exit 1
rm -f "$UPDATER_DEST/ndt7-LICENSE.txt"
mkdir -p "$APP_PATH/Contents/Resources/assets" || exit 1
for asset in favicon.ico feiling_logo.png line_offical_qrcode.png; do
    cp "assets/$asset" "$APP_PATH/Contents/Resources/assets/$asset" || exit 1
done
if [ "$USE_REAL_SIGNING" = true ]; then
    codesign --force --timestamp --options runtime --sign "$DEVELOPER_ID" "$UPDATER_DEST/ndt7-client" || exit 1
fi
echo "✓ updater 已加入 bundle"

# 5. 程式碼簽名
echo "[5/8] 進行程式碼簽名..."
if [ "$USE_REAL_SIGNING" = true ]; then
    # 使用 Developer ID 簽名
    echo "  使用 Developer ID 簽名..."
    
    # 步驟1: 簽名所有內部框架和可執行檔（但不包括主執行檔）
    echo "  簽名內部組件..."
    if [ -d "$APP_PATH/Contents/Frameworks" ]; then
        find "$APP_PATH/Contents/Frameworks" -type f -name "*.dylib" -exec codesign --force --timestamp --options runtime --sign "$DEVELOPER_ID" {} \; 2>/dev/null || true
    fi
    
    # 簽名 updater
    if [ -f "$APP_PATH/Contents/MacOS/updater" ]; then
        codesign --force --timestamp --options runtime --sign "$DEVELOPER_ID" "$APP_PATH/Contents/MacOS/updater"
    fi
    
    # 步驟2: 簽名整個 app（不使用 --deep，因為內部已經簽名）
    echo "  簽名應用程式..."
    codesign --force --timestamp --options runtime --sign "$DEVELOPER_ID" "$APP_PATH"
    
    # 驗證簽名
    echo "  驗證簽名..."
    codesign --verify --strict --verbose=2 "$APP_PATH"
    if [ $? -eq 0 ]; then
        echo "✓ 程式碼簽名成功"
    else
        echo "❌ 程式碼簽名失敗"
        echo "嘗試查看詳細錯誤..."
        codesign -dvvv "$APP_PATH"
        exit 1
    fi
else
    # 使用 ad-hoc 簽名
    echo "  使用 ad-hoc 簽名..."
    codesign --force --deep --sign - "$APP_PATH"
    codesign --verify --deep --strict "$APP_PATH" || exit 1
    xattr -cr "$APP_PATH" 2>/dev/null || true
    echo "✓ ad-hoc 簽名完成"
fi

# 6. 公證（Notarization）
if [ "$USE_NOTARIZATION" = true ]; then
    echo "[6/8] 進行 Apple 公證..."
    
    # 創建 zip 進行公證
    ZIP_PATH="target/notarization-temp.zip"
    ditto -c -k --keepParent "$APP_PATH" "$ZIP_PATH"
    
    echo "  上傳到 Apple 進行公證..."
    xcrun notarytool submit "$ZIP_PATH" \
        --apple-id "$APPLE_ID" \
        --team-id "$TEAM_ID" \
        --password "$APP_PASSWORD" \
        --wait
    
    if [ $? -eq 0 ]; then
        echo "✓ 公證成功"
        
        # 裝訂公證票據
        echo "  裝訂公證票據..."
        xcrun stapler staple "$APP_PATH"
        if [ $? -eq 0 ]; then
            echo "✓ 票據裝訂成功"
        else
            echo "⚠️  票據裝訂失敗（但不影響使用）"
        fi
    else
        echo "❌ 公證失敗"
        echo "提示：檢查 Apple ID、Team ID 和 App-Specific Password 是否正確"
        # 不退出，繼續打包；但結尾不可再宣稱已完成公證
        USE_NOTARIZATION=false
    fi
    
    # 清理臨時檔案
    rm -f "$ZIP_PATH"
else
    echo "[6/8] 跳過公證步驟"
fi

# 7. 打包
echo "[7/8] 建立 tar.gz 壓縮包..."
PACKAGE_DIR="target/package-macos"
mkdir -p "$PACKAGE_DIR"

APP_DIR=$(dirname "$APP_PATH")
APP_NAME=$(basename "$APP_PATH")

cd "$APP_DIR"
TAR_NAME="feiling-client-$VERSION-macos.tar.gz"
TAR_PATH="$(pwd)/../../$TAR_NAME"

COPYFILE_DISABLE=1 tar -czf "$TAR_PATH" "$APP_NAME"
cd - > /dev/null

mv "$TAR_PATH" "target/$TAR_NAME" 2>/dev/null || true
echo "✓ 壓縮包已建立: target/$TAR_NAME"

# 8. 計算 SHA256
echo "[8/8] 計算 SHA256 校驗碼..."
HASH=$(shasum -a 256 "target/$TAR_NAME" | awk '{print $1}')
FILE_SIZE=$(stat -f%z "target/$TAR_NAME")
FILE_SIZE_MB=$(echo "scale=2; $FILE_SIZE / 1024 / 1024" | bc)

echo ""
echo "==========================================="
echo "  打包完成！"
echo "==========================================="
echo ""
echo "檔案位置: target/$TAR_NAME"
echo "檔案大小: ${FILE_SIZE_MB} MB ($FILE_SIZE bytes)"
echo "SHA256:   $HASH"
echo ""

if [ "$USE_REAL_SIGNING" = true ]; then
    echo "✅ 已使用 Developer ID 簽名"
    if [ "$USE_NOTARIZATION" = true ]; then
        echo "✅ 已完成 Apple 公證"
        echo ""
        echo "用戶可以直接安裝，無需任何額外步驟！"
    else
        echo "⚠️  未完成公證，用戶首次安裝時需要："
        echo "   按住 Control 鍵點擊應用程式 -> 選擇「打開」"
    fi
else
    echo "⚠️  使用 ad-hoc 簽名，用戶需要手動允許執行"
fi

echo ""
echo "請將此檔案上傳到後端管理介面進行版本發布"
echo ""
