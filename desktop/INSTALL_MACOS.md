# macOS 安裝說明

## 安裝

請先用 Finder 把 FeilingClient 從磁碟映像檔**拖到「應用程式」資料夾**再開啟。不要在「下載項目」或
磁碟映像檔裡直接開啟：從那裡執行的那一份不能自動更新，也不會設定登入時啟動。

經過 Apple 公證的版本可以直接開啟，不需要下面的步驟。

## 如果 macOS 說無法打開

未經 Apple 公證的版本（ad-hoc 簽名）第一次開啟會被 Gatekeeper 擋下。請先確認這份程式是從
斐嶺資訊取得的，再依下列方式允許這一個應用程式。**不要關閉整個 Gatekeeper。**

較新的 macOS（系統設定介面）：

1. 開啟 FeilingClient。系統會說無法打開，請按「完成」，不要按「丟到垃圾桶」。
2. 開啟「系統設定」>「隱私權與安全性」，往下捲到「安全性」。
3. 在提到 FeilingClient 已被阻擋的那一行按「仍要打開」，輸入密碼或使用 Touch ID。
4. 之後若再出現一次確認，選「打開」。之後就不會再詢問。

較舊的 macOS（系統偏好設定介面）：

1. 嘗試開啟應用程式，出現安全提示時點擊「取消」。
2. 前往「系統偏好設定」>「安全性與隱私」>「一般」，點擊「強制打開」或「仍要打開」。
3. 再次開啟應用程式。

### 上面的方式行不通時

可以在「終端機」只移除這個應用程式的隔離標記：

```bash
xattr -d com.apple.quarantine /Applications/FeilingClient.app
```

這等於告訴 macOS 不必檢查這份程式，所以只在確定來源可信時才這樣做。

## 檢查簽名

```bash
codesign -dv /Applications/FeilingClient.app
```

ad-hoc 簽名的版本會顯示 `Signature=adhoc`；以 Developer ID 簽名的版本會顯示 `Authority=Developer ID Application: …`。

## 常見問題

**Q: 為什麼會被擋下？**
A: ad-hoc 簽名只能確保程式在簽名後沒有被改動，不能證明發行者是誰，也沒有經過 Apple 公證。

**Q: 這樣安全嗎？**
A: 取決於來源。請只安裝從斐嶺資訊取得的版本；有疑問請聯絡 service@feiling.com.tw。
