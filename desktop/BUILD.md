# 建置說明

這份說明對應 `desktop/`（Windows 10/11 與 macOS）。`windows7/` 是另一份原始碼，見文末。

## 先看這三點

- **伺服器位址在編譯時決定。** 環境變數 `API_BASE_URL` 沒設定時，程式會連 `http://127.0.0.1:8000`
  （見 `src/config.rs`）。`build-windows-on-macos.sh` 例外，它預設用 `https://eis.feiling.com.tw`。
- **打包腳本會改檔案。** `build-windows.ps1`、`build-windows-msi.ps1`、`build-macos.sh`、
  `build-macos-signed.sh` 會把版本號寫回 `Cargo.toml` 與 `assets/macos/Info.plist`；
  不帶版本號執行時版本會變成 `0.1.0`。
- **自己建置的版本不能用官方的更新檔。** 更新檔必須有發行者簽章才會套用，公鑰在
  `shared/update-keys/`，私鑰不在這個儲存庫。要自行發布更新，請換成自己的金鑰。

## 需要的工具

- Rust（stable）與 Dioxus CLI（`dx`）。
- Go 與 git：`build-network-helper.sh` 會從 GitHub 取得固定版本的 `ndt7-client-go` 並編譯成
  `ndt7-client`（網路測速用），需要網路連線。
- Windows 原生建置：WiX Toolset 3.11 以上（只有做 MSI 時需要）。
- 在 macOS 上交叉編譯 Windows 版：`mingw-w64`、`wixl`（msitools）、`zip`。

## 只編譯

```bash
cd desktop
API_BASE_URL=https://your-server.example cargo build --release
cargo build --release --manifest-path updater/Cargo.toml
cargo build --release --manifest-path status-viewer/Cargo.toml   # Windows 的狀態小程式
```

這只產生執行檔，不是可安裝的套件。

## Windows 10/11

| 腳本 | 在哪裡執行 | 產出 |
|---|---|---|
| `build-windows-on-macos.sh [版本]` | macOS | `target/packages/feiling-client-<版本>-windows-x64.msi` 與 `.zip` |
| `build-windows.ps1 -Version <版本> -ApiUrl <網址>` | Windows | `target/feiling-client-<版本>-windows-x64.zip` |
| `build-windows-msi.ps1 -Version <版本> -ApiUrl <網址>` | Windows | `target/feiling-client-<版本>-windows.msi` |

套件根目錄的內容：`FeilingClient.exe`、`updater.exe`、`FeilingClientStatus.exe`、`ndt7-client.exe`、
`ndt7-LICENSE.txt`、`WebView2Loader.dll`、`service-build.json`、`assets/`（圖示、標誌、QR code）。
MSI 與更新用的 ZIP 是同一份內容；MSI 另外包含 `installer/msi-actions` 的自訂動作。

`build-windows-on-macos.sh` 預設會找一份固定的 `updater.exe`（`client-updater-baseline/`，不在這個儲存庫），
找不到就停止。自行建置請加 `FEILING_UPDATER_NEW_BASELINE=1`，改用剛編譯出來的 updater。

## macOS

| 腳本 | 簽名 | 產出 |
|---|---|---|
| `build-macos.sh <版本> [API 網址]` | ad-hoc，未公證 | `target/feiling-client-<版本>-macos.tar.gz` |
| `build-macos-signed.sh <版本> [API 網址]` | Developer ID 並送 Apple 公證 | 同上 |
| `create-dmg.sh <版本> [.app 路徑]` | DMG 本身只做 ad-hoc 簽名 | DMG 映像檔 |
| `package-macos-universal.sh` | 無 | 把 arm64 與 x86_64 合成通用版；需要一份既有的套件當範本 |
| `macos-bundle/package.py` | ad-hoc，未公證 | 由通用版執行檔組出 `FeilingClient.app`、更新檔 tar.gz 與 DMG，不需要既有套件；用法見檔頭 |

App 是 `FeilingClient.app`，`Contents/MacOS/` 內有 `FeilingClient`、`updater`、`ndt7-client`。
`build-macos.sh` 的壓縮檔另外附上 `INSTALL_MACOS.md`。
Developer ID 的設定見 `APPLE_DEVELOPER_SETUP.md`。未公證的版本第一次開啟會被 macOS 擋下，
處理方式見 `INSTALL_MACOS.md`。

## 自動更新怎麼運作

1. 程式向伺服器查詢 `/api/client/version?platform=<平台>`。
2. 有新版時下載套件（Windows 是 ZIP，macOS 是 tar.gz）。下載網址必須是 https（與 `API_BASE_URL` 同來源時例外），
   不能帶帳號密碼，而且伺服器必須列出檔案大小。
3. 檢查大小與 SHA-256，再驗證發行者簽章；任何一項不符就不套用。
4. 交給 `updater` 備份舊版、換上新版並重新啟動；失敗時還原。

伺服器端（版本管理、上傳套件）不在這個儲存庫。

## Windows 7

`windows7/` 是另一份原始碼，目標是 `x86_64-win7-windows-msvc`，並使用 `vendor/` 內修改過的相依元件。
主程式的編譯方式（需要 nightly 與 `build-std`）：

```bash
cd windows7
cargo +nightly build -Z build-std=std,panic_abort --target x86_64-win7-windows-msvc \
  --release --locked --no-default-features --features desktop,win7-compat
```

還需要一個能連結 MSVC 目標的連結器與 Windows SDK 函式庫；在 Windows 上裝了 Visual Studio Build Tools 即可，
`.github/workflows/build.yml` 的 `windows7` 工作就是這樣建置的。

Windows 7 的更新程式是另一份原始碼，在儲存庫根目錄的 `release-updater-0736/updater/`（不是 `desktop/updater/`），
以同樣的目標與旗標編譯。這份原始碼是凍結的：正式發行沿用同一顆已驗收的 `updater.exe`，內容有變動就必須重新驗收。

打包成更新檔（ZIP）與安裝檔（MSI）用 `windows7/packaging/package.py`，在 Linux 或 macOS 上執行，需要
`wixl`、`msitools` 與 `mingw-w64`：

```bash
FEILING_WIN7_APP=<FeilingClient.exe> FEILING_WIN7_UPDATER=<updater.exe> \
FEILING_UPDATER_NEW_BASELINE=1 FEILING_WIN7_OUTPUT_DIR=<尚不存在的輸出資料夾> \
  python3 windows7/packaging/package.py
```

同一個資料夾裡的 `Win7Prerequisite.c` 是安裝檔的自訂動作（檢查必要條件、整理已完成的更新紀錄），
`major.wxs` 是安裝檔範本，`prepare-channel-package.py` 產生更新檔內的檔案清單。
該目錄下的 `build-windows*.ps1`、`build-windows-on-macos.sh`、`package-macos-universal.sh`
是從 `desktop/` 沿用的，未針對 Windows 7 驗證。
