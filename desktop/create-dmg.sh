#!/bin/bash
# 創建 macOS DMG 安裝程式
# 使用方式: ./create-dmg.sh [版本號] [.app 路徑]

VERSION="${1:-0.1.0}"
APP_PATH="${2:-target/dx/FeilingClient/bundle/macos/bundle/macos/FeilingClient.app}"

echo "====================================="
echo "  創建 DMG 安裝程式"
echo "  版本: $VERSION"
echo "====================================="
echo ""

# 檢查 .app 是否存在
if [ ! -d "$APP_PATH" ]; then
    echo "❌ 找不到 .app: $APP_PATH"
    exit 1
fi

# 創建臨時目錄
TEMP_DIR="target/dmg-temp"
rm -rf "$TEMP_DIR"
mkdir -p "$TEMP_DIR"

echo "[1/5] 準備 DMG 內容..."

# 複製 .app 到臨時目錄
cp -R "$APP_PATH" "$TEMP_DIR/"
APP_NAME=$(basename "$APP_PATH")

# 創建 Applications 連結（方便用戶拖放）
ln -s /Applications "$TEMP_DIR/Applications"

# 創建簡單的安裝說明
cat > "$TEMP_DIR/安裝說明.txt" << 'EOF'
Feiling EIS Client - 安裝說明
==========================================

1. 將「FeilingClient.app」拖放到「Applications」資料夾。
   請不要直接在這個映像檔或「下載項目」裡開啟：那樣不能自動更新，也不會設定登入時啟動。
2. 從「應用程式」資料夾開啟 FeilingClient。

如果 macOS 說無法打開（未經公證的版本才會出現）：
1. 在提示視窗按「完成」，不要按「丟到垃圾桶」。
2. 開啟「系統設定」>「隱私權與安全性」，往下捲到「安全性」。
3. 在提到 FeilingClient 已被阻擋的那一行按「仍要打開」。

請只安裝從斐嶺資訊取得的版本。如有問題請聯絡 service@feiling.com.tw。
EOF

echo "✓ DMG 內容準備完成"

# 創建 DMG
echo "[2/5] 創建 DMG 映像檔..."
DMG_NAME="feiling-client-$VERSION-macos.dmg"
DMG_PATH="target/$DMG_NAME"

# 刪除舊的 DMG
rm -f "$DMG_PATH"

# 創建 DMG（使用 hdiutil）
hdiutil create -volname "Feiling EIS Client $VERSION" \
    -srcfolder "$TEMP_DIR" \
    -ov -format UDZO \
    "$DMG_PATH"

if [ $? -ne 0 ]; then
    echo "❌ DMG 創建失敗"
    exit 1
fi

echo "✓ DMG 創建完成"

# 清理臨時目錄
echo "[3/5] 清理臨時檔案..."
rm -rf "$TEMP_DIR"

# 簽名 DMG（ad-hoc）
echo "[4/5] 簽名 DMG..."
codesign --force --sign - "$DMG_PATH" 2>/dev/null || true

# 計算 SHA256
echo "[5/5] 計算校驗碼..."
HASH=$(shasum -a 256 "$DMG_PATH" | awk '{print $1}')
FILE_SIZE=$(stat -f%z "$DMG_PATH")
FILE_SIZE_MB=$(echo "scale=2; $FILE_SIZE / 1024 / 1024" | bc)

echo ""
echo "====================================="
echo "  DMG 創建完成！"
echo "====================================="
echo ""
echo "檔案位置: $DMG_PATH"
echo "檔案大小: ${FILE_SIZE_MB} MB"
echo "SHA256:   $HASH"
echo ""
echo "用戶安裝步驟："
echo "1. 雙擊 DMG 檔案"
echo "2. 將應用程式拖放到 Applications 資料夾"
echo "3. 首次開啟時按住 Control 鍵點擊應用程式，選擇「打開」"
echo ""
