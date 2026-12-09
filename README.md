# Feiling EIS Client（斐嶺資訊客戶端）

斐嶺資訊 EIS 系統的桌面客戶端。安裝在客戶的電腦上，登入後把該電腦的硬體、軟體與磁碟健康狀態回報給
EIS 伺服器，並接收伺服器的通知。以 Rust 與 [Dioxus](https://dioxuslabs.com/) 0.7 撰寫。

這份儲存庫的內容對應 **0.7.38**（尚未發布）。

## 支援平台

| 平台 | 原始碼 | 安裝檔 | 更新檔 |
|---|---|---|---|
| Windows 10 / 11（x64） | `desktop/` | MSI | ZIP |
| Windows 7 SP1（x64） | `windows7/` | MSI | ZIP |
| macOS | `desktop/` | DMG | tar.gz |

## 這個程式會做什麼

- 以 EIS 帳號登入；登入狀態存在本機（Windows 以 DPAPI 加密）。
- 蒐集這台電腦的硬體（主機板、處理器、記憶體、磁碟與 S.M.A.R.T.）、作業系統與已安裝軟體清單，
  **傳送到 `eis.feiling.com.tw`**。這項回報可以在安裝時、登入時或程式內關閉。
- 透過 MQTT（TLS）接收通知與盤點要求。
- 自動更新：更新檔必須有發行者的簽章（公鑰在 `desktop/shared/update-keys/`）才會套用。
- 工具箱：數個 Windows 設定修復工具；會變更系統設定的項目在執行前會列出內容並要求確認，並可還原。
- Windows 10/11 上以系統服務執行，另有狀態小程式顯示在使用者桌面。

## 目錄

- `desktop/`：Windows 10/11 與 macOS 的主程式。`updater/` 是獨立的更新程式，`status-viewer/` 是狀態小程式，
  `installer/` 與 `wix/` 是 MSI 安裝檔與其自訂動作。
- `windows7/`：Windows 7 版本（另一份原始碼，使用 `vendor/` 內修改過的相依元件）。`packaging/` 是它的
  更新檔與 MSI 安裝檔的打包程式。
- `release-updater-0736/`：Windows 7 版本的更新程式（凍結，內容變動就要重新驗收）。
- `shared/`：兩個版本共用的程式。
- `vendor/`：修改過的第三方元件，各自保留原授權：`tao`（Apache-2.0）、`tray-icon`（MIT 或 Apache-2.0）、
  `webview2-com-sys`（MIT，上游 <https://github.com/wravery/webview2-rs>；內含微軟的 WebView2 載入器）。

建置方式見 `desktop/BUILD.md`。第三方元件的授權見 `vendor/README.md` 與 `licenses/`。

## 隱私權

本程式會把電腦的硬體與軟體清單回報給斐嶺資訊的伺服器，這項回報可以在安裝時、登入時或程式內關閉。
傳送哪些資料、傳給誰、保存多久，見 [隱私權政策](PRIVACY.md)。安裝畫面也會顯示這份說明。

對外 IP 查詢使用 api.ipify.org、icanhazip.com、ifconfig.me；網路測速使用
[Measurement Lab](https://www.measurementlab.net/privacy/)。兩者都只在開啟資料回報時使用。

## 解除安裝

- Windows：「設定 → 應用程式」或「控制台 → 程式和功能」移除「Feiling EIS Client」。
- macOS：把 `FeilingClient.app` 從「應用程式」移到垃圾桶。

留在電腦上的資料夾與清除方式見 [隱私權政策](PRIVACY.md)。

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

（上面這行是申請中的狀態：通過審核後，Windows 安裝檔與執行檔才會以 SignPath Foundation 的憑證簽章。）

- 發行檔只由這個儲存庫的原始碼，經 [GitHub Actions](.github/workflows/build.yml) 建置後簽章；每一次簽章都要人工核准。
- Committers and reviewers：[z9760405](https://github.com/z9760405)（斐嶺資訊有限公司）
- Approvers：[z9760405](https://github.com/z9760405)
- 外部的修改一律經 pull request，由上述成員審查後才合併。
- 隱私權政策：[PRIVACY.md](PRIVACY.md)

## 回報安全問題

請寄到 service@feiling.com.tw，不要開公開的 issue。

## 授權

除 `vendor/` 內的第三方元件外，本專案以 MIT 或 Apache-2.0 雙授權釋出，任選其一：

- [LICENSE-MIT](LICENSE-MIT)
- [LICENSE-APACHE](LICENSE-APACHE)

Copyright (c) 2026 斐嶺資訊有限公司
