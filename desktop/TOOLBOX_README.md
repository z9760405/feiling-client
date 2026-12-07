# Windows 網路芳鄰修復工具

## 功能說明

此工具用於修復 Windows 10/11（特別是 24H2 更新後）無法訪問網路芳鄰（SMB 共享）和網路列印機的問題。

## 使用方法

1. 開啟客戶端程式（需要系統管理員權限）
2. 點擊左側 Sidebar 的「🧰 工具箱」
3. 點擊「修復 WIN10/WIN11 網路芳鄰」按鈕
4. 程式會先列出將要變更的設定並要求確認
5. 等待修復完成
6. **重新啟動電腦**使設定生效

## 還原

執行前的設定會記在 `HKLM\SOFTWARE\FeilingClient\ToolboxBackup\SmbFix`。
要改回原本的設定，請按工具箱裡的「還原網路芳鄰設定」。

## 修復內容

此工具會自動進行以下設定：

### 1. 啟用不安全的來賓登入

- **註冊表路徑**：`HKLM\SOFTWARE\Policies\Microsoft\Windows\LanmanWorkstation`
- **項目**：`AllowInsecureGuestAuth = 1`
- **說明**：允許訪問不需要密碼的舊式網路共享

### 2. 修改列印安全性設定

- **RPC 認證等級**：
  - 路徑：`HKLM\SYSTEM\CurrentControlSet\Control\Print`
  - 項目：`RpcAuthnLevelPrivacyEnabled = 0`
- **驅動安裝權限**：
  - 路徑：`HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint`
  - 項目：`RestrictDriverInstallationToAdministrators = 0`

### 3. 關閉 SMB 簽署強制要求

- **PowerShell 命令**：`Set-SmbClientConfiguration -RequireSecuritySignature $false -Force`
- **說明**：允許連接不支援 SMB 簽署的舊設備

## 注意事項

⚠️ **安全性警告**：

- 此工具會降低某些安全性設定以提高相容性
- 僅在受信任的網路環境中使用
- 建議僅在需要訪問舊設備時使用
- `RestrictDriverInstallationToAdministrators = 0` 會讓一般使用者也能安裝印表機驅動程式，
  等於取消微軟針對 PrintNightmare（CVE-2021-34527）加上的限制
- 不再需要時請用「還原網路芳鄰設定」改回去

⚠️ **管理員權限**：

- 必須以管理員身份運行才能修改註冊表和系統設定
- 如果權限不足，部分設定可能會失敗

✅ **重新啟動**：

- 所有設定需要重新啟動電腦才能完全生效
- 建議完成後立即重啟

## 技術實現

- **註冊表操作**：使用 Rust `winreg` crate 安全操作 Windows 註冊表
- **PowerShell 執行**：通過 `std::process::Command` 執行系統命令
- **非阻塞執行**：使用 `tokio::task::spawn_blocking` 避免 UI 凍結
- **平台檢測**：自動檢測作業系統，非 Windows 平台會顯示不支援提示

## 故障排除

### 問題：「無法開啟註冊表」

**解決方法**：確認是否以管理員身份運行程式

### 問題：「PowerShell 命令失敗」

**解決方法**：

1. 確認是否以管理員身份運行
2. 檢查 PowerShell 是否可用
3. 嘗試手動在 PowerShell 中執行命令

### 問題：修復後仍無法訪問網路芳鄰

**解決方法**：

1. 確認已重新啟動電腦
2. 檢查網路連線狀態
3. 確認目標共享資料夾的權限設定
4. 檢查防火牆設定

## 參考資料

- [Windows 24H2 SMB 問題](https://learn.microsoft.com/zh-tw/windows-server/storage/file-server/troubleshoot/smb-known-issues)
- [網路芳鄰故障排除](https://learn.microsoft.com/zh-tw/troubleshoot/windows-client/networking/)
