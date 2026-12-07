# Apple Developer 簽名設置指南

如果您已經有 Apple Developer 帳號，按照以下步驟設置自動簽名和公證。

## 步驟一：獲取 Developer ID 憑證

### 1. 查看您的 Developer ID

在終端機執行：

```bash
security find-identity -v -p codesigning
```

#### 如果只有一個憑證（輸出範例）：

```
1) XXXXXXXXXXXXXXXX "Developer ID Application: Your Name (TEAM12345)"
```

記下這個完整的名稱（包括雙引號內的所有內容）。

#### 如果有多個憑證（常見情況）：

```
1) AAAAAAAAAAAAAAAA "Developer ID Application: Company A (TEAMA1234)"
2) BBBBBBBBBBBBBBBB "Developer ID Application: Company B (TEAMB5678)"
3) CCCCCCCCCCCCCCCC "Apple Development: Your Name (TEAMC9012)"
4) DDDDDDDDDDDDDDDD "iPhone Developer: Your Name (TEAMD3456)"
```

**如何選擇：**

1. **尋找 "Developer ID Application"**（不是 "Apple Development" 或 "iPhone Developer"）
2. **檢查公司名稱** - 選擇您要用來簽名的公司/團隊
3. **檢查有效期** - 確保憑證未過期

**快速過濾顯示：**

```bash
security find-identity -v -p codesigning | grep "Developer ID Application"
```

輸出：

```
1) AAAAAAAAAAAAAAAA "Developer ID Application: Company A (TEAMA1234)"
2) BBBBBBBBBBBBBBBB "Developer ID Application: Company B (TEAMB5678)"
```

選擇您要使用的那一個（通常是您的公司名稱）。

### 2. 如果沒有憑證，需要創建

1. 前往 https://developer.apple.com/account/resources/certificates/list
2. 點擊「+」創建新憑證
3. 選擇「Developer ID Application」
4. 按照指示完成創建
5. 下載並雙擊安裝到 Keychain

## 步驟二：獲取 Team ID

### 方法一：從 Apple Developer 網站

1. 登入 https://developer.apple.com/account
2. 在右上角會看到您的 Team ID（10 個字元）

### 方法二：從憑證中提取

```bash
security find-identity -v -p codesigning | grep "Developer ID"
```

括號內的就是 Team ID，例如：`(TEAM12345)`

## 步驟三：創建 App-Specific Password

這是用於公證（Notarization）的密碼：

1. 前往 https://appleid.apple.com/account/manage
2. 登入您的 Apple ID
3. 在「安全性」區域，找到「App 專用密碼」
4. 點擊「產生密碼」
5. 輸入標籤名稱（例如：Feiling Client Notarization）
6. 複製生成的密碼（格式：xxxx-xxxx-xxxx-xxxx）

## 步驟四：設置環境變數

### 方法一：在配置文件中設置（推薦）

編輯 `~/.zshrc`（如果使用 zsh）或 `~/.bash_profile`（如果使用 bash）：

```bash
nano ~/.zshrc
```

添加以下內容（替換為您的實際資訊）：

```bash
# Apple Developer 簽名配置
export APPLE_DEVELOPER_ID="Developer ID Application: Your Name (TEAM12345)"
export APPLE_ID="your@apple.com"
export APPLE_TEAM_ID="TEAM12345"
export APPLE_APP_PASSWORD="xxxx-xxxx-xxxx-xxxx"
```

> 注意：這樣寫會把 App 專用密碼以明文留在設定檔裡。只在自己專用、有磁碟加密的建置機器上這樣做，
> 並把檔案權限設為只有自己能讀（`chmod 600 ~/.zshrc`）；不要把這些值寫進腳本或提交到版本控制。
> 不指定版本號執行建置腳本時，版本會被設成 `0.1.0` 並寫回 `Cargo.toml` 與 `Info.plist`，請務必帶版本號。

儲存後，重新載入配置：

```bash
source ~/.zshrc
```

### 方法二：臨時設置（每次都要執行）

```bash
export APPLE_DEVELOPER_ID="Developer ID Application: Your Name (TEAM12345)"
export APPLE_ID="your@apple.com"
export APPLE_TEAM_ID="TEAM12345"
export APPLE_APP_PASSWORD="xxxx-xxxx-xxxx-xxxx"
```

## 步驟五：驗證配置

### 1. 驗證環境變數已設置

```bash
echo "Developer ID: $APPLE_DEVELOPER_ID"
echo "Apple ID: $APPLE_ID"
echo "Team ID: $APPLE_TEAM_ID"
echo "Password: ${APPLE_APP_PASSWORD:0:4}****"  # 只顯示前4個字元
```

預期輸出：

```
Developer ID: Developer ID Application: Your Name (TEAM12345)
Apple ID: your@apple.com
Team ID: TEAM12345
Password: abcd****
```

### 2. 測試憑證是否可用

創建一個測試檔案並簽名：

```bash
# 創建測試檔案
echo "test" > /tmp/test.txt

# 嘗試簽名
codesign --sign "$APPLE_DEVELOPER_ID" /tmp/test.txt

# 如果成功，會顯示：
# /tmp/test.txt: signed
```

如果出錯，常見問題：

- **"certificate not found"** - 憑證名稱錯誤，請重新檢查
- **"User interaction is not allowed"** - 可能需要解鎖 Keychain
- **"certificate has expired"** - 憑證已過期，需要重新創建

### 3. 檢查憑證有效期

```bash
security find-certificate -c "$APPLE_DEVELOPER_ID" -p | openssl x509 -noout -dates
```

會顯示：

```
notBefore=Jan 25 00:00:00 2025 GMT
notAfter=Jan 25 23:59:59 2028 GMT
```

確保 `notAfter` 日期在未來。

## 步驟六：使用新的建置腳本

### 使用完整簽名和公證

```bash
./build-macos-signed.sh 0.1.0
```

這個腳本會：

1. ✅ 使用您的 Developer ID 簽名
2. ✅ 上傳到 Apple 進行公證
3. ✅ 裝訂公證票據
4. ✅ 打包成 tar.gz

**結果：用戶可以直接安裝，完全不需要任何手動操作！**

### 只使用簽名（不公證）

如果您只想簽名但暫時不公證，設置環境變數時只設置 `APPLE_DEVELOPER_ID`：

```bash
export APPLE_DEVELOPER_ID="Developer ID Application: Your Name (TEAM12345)"
./build-macos-signed.sh 0.1.0
```

用戶首次安裝時需要：按住 Control 鍵點擊應用程式 -> 選擇「打開」（只需一次）

## 常見問題

### Q: 公證需要多久？

A: 通常 5-15 分鐘，最長可能 1 小時。

### Q: 公證失敗怎麼辦？

A: 檢查錯誤訊息：

```bash
xcrun notarytool log <submission-id> --apple-id your@apple.com --team-id TEAMID --password xxxx
```

### Q: 每次建置都要公證嗎？

A: 是的，每個新版本都需要重新簽名和公證。

### Q: 可以自動化嗎？

A: 可以！設置好環境變數後，執行 `./build-macos-signed.sh` 就會自動完成所有步驟。

### Q: 如何驗證公證成功？

A:

```bash
spctl -a -vvv -t exec target/dx/FeilingClient/bundle/macos/bundle/macos/FeilingClient.app
```

成功的輸出會包含：`accepted`

## 快速開始檢查清單

- [ ] 已有 Apple Developer 帳號（$99/年）
- [ ] 已創建 Developer ID Application 憑證
- [ ] 已記錄 Developer ID 完整名稱
- [ ] 已記錄 Team ID
- [ ] 已創建 App-Specific Password
- [ ] 已設置環境變數
- [ ] 已測試 `build-macos-signed.sh`

完成後，您的用戶體驗將是：

1. 下載 .tar.gz
2. 解壓縮
3. 雙擊打開 - 完成！✨

沒有任何安全警告或額外步驟！

## 故障排除

### 問題 1: 簽名時出現「sealed resource directory is invalid」

**錯誤訊息**：

```
the sealed resource directory is invalid
```

**原因**：在已簽名的內部組件上使用 `--deep` 選項會破壞資源目錄的封印。

**解決方案**：已在 `build-macos-signed.sh` 中修正，使用正確的簽名順序：

1. 先簽名框架和內部可執行檔
2. 最後簽名整個應用程式（不使用 `--deep`）

### 問題 2: 應用程式無法開啟「executable is missing」

**錯誤訊息**：

```
The application cannot be opened because its executable is missing.
```

**原因**：`Info.plist` 中的 `CFBundleExecutable` 與實際執行檔名稱不符。

**解決方案**：確保 `assets/macos/Info.plist` 中的執行檔名稱與 `Cargo.toml` 裡 `[[bin]]` 的 `name` 一致（不是 `[package]` 的名稱）：

Cargo.toml:

```toml
[[bin]]
name = "FeilingClient"
```

Info.plist:

```xml
<key>CFBundleExecutable</key>
<string>FeilingClient</string>  <!-- 必須完全一致 -->
```

### 問題 3: 證書沒有私鑰

**症狀**：使用 Keychain Access 申請證書後，簽名時出錯。

**原因**：憑證對應的私鑰不在這台 Mac 的鑰匙圈裡（例如 CSR 是在另一台電腦上產生的）。

**解決方案**：在要簽名的這台 Mac 上用「鑰匙圈存取」>「憑證輔助程式」>「從憑證授權要求憑證」產生 CSR，再用它到 Apple Developer 網站重新申請憑證；或從原本那台電腦匯出含私鑰的 .p12 再匯入。

### 問題 4: 應用程式顯示「已損毀或不完整」

**原因**：應用程式未簽名或簽名無效。

**解決方案**：

```bash
# 檢查簽名狀態
codesign -dvvv "FeilingClient.app"

# 應該看到：
# Authority=Developer ID Application: Your Name (TEAMID)

# 如果沒有，重新建置：
./build-macos-signed.sh 0.1.0
```

### 問題 5: 找不到 Developer ID

**錯誤訊息**：

```
Error: No identity found matching "Developer ID Application: ..."
```

**解決方案**：

```bash
# 檢查證書是否安裝
security find-identity -v -p codesigning | grep "Developer ID Application"

# 應該看到類似：
# 1) ABC123... "Developer ID Application: Your Name (TEAMID)"

# 如果沒有，重新匯入證書和私鑰
```
