# Windows 客戶端打包腳本
# 用於自動更新系統的可執行檔案打包
#
# 使用方式:
#   .\build-windows.ps1 -Version "0.2.0"
#   .\build-windows.ps1 -Version "0.2.0" -ApiUrl "https://eis.feiling.com.tw"

param(
    [Parameter(Position=0)]
    [string]$Version = "0.1.0",
    [Parameter(Position=1)]
    [string]$ApiUrl = ""
)

# 檢查是否有誤傳參數格式（例如 Version="0.2.0"）
if ($Version -match '^Version=(.+)$') {
    Write-Host "⚠️  偵測到錯誤的參數格式" -ForegroundColor Yellow
    Write-Host "正在自動修正..." -ForegroundColor Yellow
    $Version = $Matches[1].Trim('"')
    Write-Host ""
}

Write-Host "=====================================" -ForegroundColor Cyan
Write-Host "  Windows 客戶端打包工具" -ForegroundColor Cyan
Write-Host "  版本: $Version" -ForegroundColor Cyan
if ($ApiUrl) {
    Write-Host "  API URL: $ApiUrl" -ForegroundColor Cyan
} else {
    Write-Host "  API URL: (使用預設值 http://127.0.0.1:8000)" -ForegroundColor Gray
}
Write-Host "=====================================" -ForegroundColor Cyan
Write-Host ""

# 0. 更新 Cargo.toml 中的版本號
Write-Host "[0/8] 更新版本號到 Cargo.toml..." -ForegroundColor Yellow

# 先備份原始檔案
Copy-Item Cargo.toml Cargo.toml.backup -Force

try {
    # 使用 .NET 方法讀取和寫入 UTF-8 without BOM
    $utf8NoBom = New-Object System.Text.UTF8Encoding $false
    $content = [System.IO.File]::ReadAllText("$PWD\Cargo.toml", $utf8NoBom)
    
    # 檢查檔案是否正常（檢查是否包含預期的字串）
    if ($content -notmatch "斐嶺資訊客戶端") {
        Write-Host "⚠️  偵測到 Cargo.toml 內容異常，正在從備份還原..." -ForegroundColor Yellow
        Copy-Item Cargo.toml.backup Cargo.toml -Force
        $content = [System.IO.File]::ReadAllText("$PWD\Cargo.toml", $utf8NoBom)
    }
    
    # 替換版本號
    $content = $content -replace '(?m)^version = ".*"', "version = `"$Version`""
    
    # 寫入檔案
    [System.IO.File]::WriteAllText("$PWD\Cargo.toml", $content, $utf8NoBom)
    Write-Host "✓ 版本號已更新為 $Version" -ForegroundColor Green
}
catch {
    Write-Host "❌ 更新版本號失敗: $_" -ForegroundColor Red
    # 還原備份
    if (Test-Path Cargo.toml.backup) {
        Copy-Item Cargo.toml.backup Cargo.toml -Force
        Write-Host "已還原備份" -ForegroundColor Yellow
    }
    exit 1
}

# 1. 編譯 updater
Write-Host "[1/8] 編譯 updater 更新程式..." -ForegroundColor Yellow
Push-Location updater
cargo build --release
if ($LASTEXITCODE -ne 0) {
    Write-Host "updater 編譯失敗！" -ForegroundColor Red
    Pop-Location
    exit 1
}
Pop-Location
Write-Host "✓ updater 編譯完成" -ForegroundColor Green

# 2. 清理舊的編譯產物
Write-Host "[2/8] 清理舊的編譯產物..." -ForegroundColor Yellow
if (Test-Path "target\release\FeilingClient.exe") {
    Remove-Item "target\release\FeilingClient.exe" -Force
}
if (Test-Path "target\dx\斐嶺資訊客戶端\release\windows\app\assets") {
    Remove-Item "target\dx\斐嶺資訊客戶端\release\windows\app\assets" -Recurse -Force
}

# 3. 編譯主程式 Release 版本
Write-Host "[3/8] 編譯主程式 Release 版本..." -ForegroundColor Yellow
if ($ApiUrl) {
    $env:API_BASE_URL = $ApiUrl
}
dx build --platform desktop --release
$BuildExitCode = $LASTEXITCODE
if ($ApiUrl) {
    Remove-Item Env:API_BASE_URL -ErrorAction SilentlyContinue
}
if ($BuildExitCode -ne 0) {
    Write-Host "主程式編譯失敗！" -ForegroundColor Red
    exit 1
}
Write-Host "✓ 主程式編譯完成" -ForegroundColor Green

# 4. 複製 assets 資料夾
Write-Host "[4/8] 複製資源檔案..." -ForegroundColor Yellow
# 先清理舊的 assets
if (Test-Path "target\dx\斐嶺資訊客戶端\release\windows\app\assets") {
    Remove-Item "target\dx\斐嶺資訊客戶端\release\windows\app\assets" -Recurse -Force
}
# 複製所有 assets
Copy-Item -Path "assets" -Destination "target\dx\斐嶺資訊客戶端\release\windows\app\assets" -Recurse -Force
Write-Host "✓ 資源檔案已複製" -ForegroundColor Green

# 驗證重要文件
$qrCodePath = "target\dx\斐嶺資訊客戶端\release\windows\app\assets\line_offical_qrcode.png"
if (Test-Path $qrCodePath) {
    $qrSize = (Get-Item $qrCodePath).Length
    Write-Host "  ✓ QR Code 圖片: $qrSize bytes" -ForegroundColor Gray
} else {
    Write-Host "  ⚠️  警告: QR Code 圖片不存在" -ForegroundColor Yellow
}

# 5. 建立打包目錄
Write-Host "[5/8] 準備打包..." -ForegroundColor Yellow
$PackageDir = "target\package-windows"
if (Test-Path $PackageDir) {
    Remove-Item $PackageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $PackageDir | Out-Null

# 複製可執行檔案、updater 和資源（統一命名為 FeilingClient.exe）
Copy-Item "target\dx\斐嶺資訊客戶端\release\windows\app\FeilingClient.exe" "$PackageDir\FeilingClient.exe"
Copy-Item "updater\target\release\updater.exe" $PackageDir
if (!(Test-Path "target\network-helper\windows-amd64\ndt7-client.exe")) {
    throw "Missing pinned NDT7 helper. Build it with build-network-helper.sh windows amd64 before packaging."
}
Copy-Item "target\network-helper\windows-amd64\ndt7-client.exe" $PackageDir
Copy-Item "target\network-helper\windows-amd64\ndt7-LICENSE.txt" $PackageDir
Copy-Item "target\dx\斐嶺資訊客戶端\release\windows\app\assets" "$PackageDir\assets" -Recurse
Write-Host "✓ 已打包 FeilingClient.exe + updater" -ForegroundColor Green

# 6. 打包成 .zip
Write-Host "[6/8] 建立 ZIP 壓縮包..." -ForegroundColor Yellow
$ZipName = "feiling-client-$Version-windows-x64.zip"
$ZipPath = "target\$ZipName"
if (Test-Path $ZipPath) {
    Remove-Item $ZipPath -Force
}
Compress-Archive -Path "$PackageDir\*" -DestinationPath $ZipPath
Write-Host "✓ 壓縮包已建立: $ZipPath" -ForegroundColor Green

# 7. 計算 SHA256
Write-Host "[7/8] 計算 SHA256 校驗碼..." -ForegroundColor Yellow
$Hash = (Get-FileHash $ZipPath -Algorithm SHA256).Hash.ToLower()
$FileSize = (Get-Item $ZipPath).Length
$FileSizeMB = [math]::Round($FileSize / 1MB, 2)

Write-Host ""
Write-Host "=====================================" -ForegroundColor Green
Write-Host "  打包完成！" -ForegroundColor Green
Write-Host "=====================================" -ForegroundColor Green
Write-Host ""
Write-Host "檔案位置: $ZipPath" -ForegroundColor Cyan
Write-Host "檔案大小: $FileSizeMB MB ($FileSize bytes)" -ForegroundColor Cyan
Write-Host "SHA256:   $Hash" -ForegroundColor Cyan
Write-Host ""
Write-Host "請將此檔案上傳到後端管理介面進行版本發布" -ForegroundColor Yellow
Write-Host ""

# 8. 將資訊保存到文件
Write-Host "[8/8] 儲存打包資訊..." -ForegroundColor Yellow
$InfoFile = "target\package-info-windows.txt"
$InfoContent = @"
Windows 客戶端打包資訊
版本: $Version
檔案: $ZipName
大小: $FileSize bytes ($FileSizeMB MB)
SHA256: $Hash
建立時間: $(Get-Date -Format "yyyy-MM-dd HH:mm:ss")
updater 版本: 0.1.0
"@

$InfoContent | Out-File -FilePath $InfoFile -Encoding UTF8
Write-Host "打包資訊已儲存至: $InfoFile" -ForegroundColor Gray
Write-Host ""
Write-Host "⚠️  注意: Cargo.toml 已更新為版本 $Version" -ForegroundColor Yellow
Write-Host "    請確認此更改並提交到版本控制" -ForegroundColor Yellow
