# Windows MSI 安裝程式打包腳本
# 需要安裝 WiX Toolset 3.11+
# 下載: https://wixtoolset.org/
#
# 使用方式:
#   .\build-windows-msi.ps1 -Version "0.2.0"
#   .\build-windows-msi.ps1 -Version "0.2.0" -ApiUrl "https://eis.feiling.com.tw"

param(
    [Parameter(Position=0)]
    [string]$Version = "0.1.0",
    [Parameter(Position=1)]
    [string]$ApiUrl = ""
)

# 檢查是否有誤傳參數格式
if ($Version -match '^Version=(.+)$') {
    Write-Host "⚠️  偵測到錯誤的參數格式" -ForegroundColor Yellow
    Write-Host "正在自動修正..." -ForegroundColor Yellow
    $Version = $Matches[1].Trim('"')
    Write-Host ""
}

Write-Host "=====================================" -ForegroundColor Cyan
Write-Host "  Windows MSI 安裝程式打包工具" -ForegroundColor Cyan
Write-Host "  版本: $Version" -ForegroundColor Cyan
if ($ApiUrl) {
    Write-Host "  API URL: $ApiUrl" -ForegroundColor Cyan
} else {
    Write-Host "  API URL: (使用預設值 http://127.0.0.1:8000)" -ForegroundColor Gray
}
Write-Host "=====================================" -ForegroundColor Cyan
Write-Host ""

# 檢查 WiX 工具
Write-Host "[0/7] 檢查 WiX Toolset..." -ForegroundColor Yellow

# 首先檢查是否在 PATH 中
$candle = Get-Command candle.exe -ErrorAction SilentlyContinue
$light = Get-Command light.exe -ErrorAction SilentlyContinue

# 如果不在 PATH 中，嘗試從常見安裝位置找
if (-not $candle -or -not $light) {
    $possiblePaths = @(
        "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin",
        "${env:ProgramFiles(x86)}\WiX Toolset v3.11\bin",
        "${env:ProgramFiles}\WiX Toolset v3.14\bin",
        "${env:ProgramFiles}\WiX Toolset v3.11\bin",
        "C:\Program Files (x86)\WiX Toolset v3.14\bin",
        "C:\Program Files (x86)\WiX Toolset v3.11\bin"
    )
    
    $wixPath = $null
    foreach ($path in $possiblePaths) {
        if (Test-Path "$path\candle.exe") {
            $wixPath = $path
            Write-Host "  找到 WiX: $wixPath" -ForegroundColor Cyan
            break
        }
    }
    
    if ($wixPath) {
        $env:PATH = "$wixPath;$env:PATH"
        $candle = Get-Command candle.exe -ErrorAction SilentlyContinue
        $light = Get-Command light.exe -ErrorAction SilentlyContinue
    }
}

if (-not $candle -or -not $light) {
    Write-Host "❌ 找不到 WiX Toolset！" -ForegroundColor Red
    Write-Host ""
    Write-Host "WiX Toolset 已安裝但無法自動偵測。" -ForegroundColor Yellow
    Write-Host "請手動將 WiX bin 目錄加入 PATH，例如：" -ForegroundColor Yellow
    Write-Host '  $env:PATH = "C:\Program Files (x86)\WiX Toolset v3.14\bin;$env:PATH"' -ForegroundColor Cyan
    Write-Host ""
    Write-Host "或從官網重新安裝: https://wixtoolset.org/releases/" -ForegroundColor Cyan
    Write-Host ""
    exit 1
}
Write-Host "✓ WiX Toolset 已就緒" -ForegroundColor Green
Write-Host "  candle: $($candle.Source)" -ForegroundColor Gray
Write-Host "  light:  $($light.Source)" -ForegroundColor Gray

# 1. 更新版本號
Write-Host "[1/7] 更新版本號到 Cargo.toml..." -ForegroundColor Yellow
Copy-Item Cargo.toml Cargo.toml.backup -Force

try {
    $utf8NoBom = New-Object System.Text.UTF8Encoding $false
    $content = [System.IO.File]::ReadAllText("$PWD\Cargo.toml", $utf8NoBom)
    
    if ($content -notmatch "斐嶺資訊客戶端") {
        Write-Host "⚠️  偵測到 Cargo.toml 內容異常，正在從備份還原..." -ForegroundColor Yellow
        Copy-Item Cargo.toml.backup Cargo.toml -Force
        $content = [System.IO.File]::ReadAllText("$PWD\Cargo.toml", $utf8NoBom)
    }
    
    $content = $content -replace '(?m)^version = ".*"', "version = `"$Version`""
    [System.IO.File]::WriteAllText("$PWD\Cargo.toml", $content, $utf8NoBom)
    Write-Host "✓ 版本號已更新為 $Version" -ForegroundColor Green
}
catch {
    Write-Host "❌ 更新版本號失敗: $_" -ForegroundColor Red
    if (Test-Path Cargo.toml.backup) {
        Copy-Item Cargo.toml.backup Cargo.toml -Force
    }
    exit 1
}

# 2. 編譯 updater
Write-Host "[2/7] 編譯 updater..." -ForegroundColor Yellow
Push-Location updater
cargo build --release
if ($LASTEXITCODE -ne 0) {
    Write-Host "updater 編譯失敗！" -ForegroundColor Red
    Pop-Location
    exit 1
}
Pop-Location
Write-Host "✓ updater 編譯完成" -ForegroundColor Green

# 3. 編譯主程式
Write-Host "[3/7] 編譯主程式..." -ForegroundColor Yellow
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

# 3.5. 驗證 canonical 主程式名稱
Write-Host "[3.5/7] 準備 WiX 來源檔案..." -ForegroundColor Yellow
$englishExe = "target\dx\斐嶺資訊客戶端\release\windows\app\FeilingClient.exe"
if (Test-Path $englishExe) {
    Write-Host "✓ 已確認 FeilingClient.exe" -ForegroundColor Green
} else {
    Write-Host "❌ 找不到主程式: $englishExe" -ForegroundColor Red
    exit 1
}

# 4. 準備 assets
Write-Host "[4/7] 複製資源檔案..." -ForegroundColor Yellow
# 清理並重新複製 assets
#if (Test-Path "target\dx\斐嶺資訊客戶端\release\windows\app\assets") {
#    Remove-Item "target\dx\斐嶺資訊客戶端\release\windows\app\assets" -Recurse -Force
#}
Copy-Item -Path "assets" -Destination "target\dx\斐嶺資訊客戶端\release\windows\app\" -Recurse -Force
Write-Host "✓ 資源檔案已複製" -ForegroundColor Green

# 驗證重要文件存在
$qrCodePath = "target\dx\斐嶺資訊客戶端\release\windows\app\assets\line_offical_qrcode.png"
$faviconPath = "target\dx\斐嶺資訊客戶端\release\windows\app\assets\favicon.ico"
if (Test-Path $qrCodePath) {
    Write-Host "  ✓ QR Code: $((Get-Item $qrCodePath).Length) bytes" -ForegroundColor Gray
} else {
    Write-Host "  ❌ QR Code 不存在！" -ForegroundColor Red
    exit 1
}
if (Test-Path $faviconPath) {
    Write-Host "  ✓ Favicon: $((Get-Item $faviconPath).Length) bytes" -ForegroundColor Gray
}

# 5. 編譯 WiX 來源
Write-Host "[5/7] 編譯 WiX 來源..." -ForegroundColor Yellow
$wixObj = "target\wix\main.wixobj"
New-Item -ItemType Directory -Force -Path "target\wix" | Out-Null

# 清理舊的編譯產物
if (Test-Path $wixObj) {
    Remove-Item $wixObj -Force
}

# 檢查自定義UI圖片
$bannerPath = "$PWD\wix\banner.bmp"
$dialogPath = "$PWD\wix\dialog.bmp"
$iconPath = "$PWD\icons\icon.ico"

# 準備 WiX 變數
$wixVars = @(
    "-dVersion=`"$Version`"",
    "-dCargoTargetBinDir=`"$PWD\target\dx\斐嶺資訊客戶端\release\windows\app`"",
    "-dUpdaterDir=`"$PWD\updater\target\release`"",
    "-dNetworkHelperDir=`"$PWD\target\network-helper\windows-amd64`"",
    "-dIconPath=`"$iconPath`""
)

# 如果有自定義banner和dialog圖片，加入參數
if (Test-Path $bannerPath) {
    $wixVars += "-dBannerPath=`"$bannerPath`""
    Write-Host "  ✓ 使用自定義 Banner: wix\banner.bmp" -ForegroundColor Cyan
}
if (Test-Path $dialogPath) {
    $wixVars += "-dDialogPath=`"$dialogPath`""
    Write-Host "  ✓ 使用自定義 Dialog: wix\dialog.bmp" -ForegroundColor Cyan
}

& candle.exe `
    -nologo `
    -arch x64 `
    @wixVars `
    -out "$wixObj" `
    wix\main-en.wxs

if ($LASTEXITCODE -ne 0) {
    Write-Host "WiX 編譯失敗！" -ForegroundColor Red
    exit 1
}
Write-Host "✓ WiX 來源編譯完成" -ForegroundColor Green

# 6. 連結生成 MSI
Write-Host "[6/7] 生成 MSI 安裝程式..." -ForegroundColor Yellow
$msiName = "feiling-client-$Version-windows.msi"
$msiPath = "target\$msiName"

& light.exe `
    -nologo `
    -ext WixUIExtension `
    -cultures:zh-TW `
    -sval `
    -out "$msiPath" `
    "$wixObj"
    "$wixObj"

if ($LASTEXITCODE -ne 0) {
    Write-Host "MSI 生成失敗！" -ForegroundColor Red
    exit 1
}
Write-Host "✓ MSI 已生成: $msiPath" -ForegroundColor Green

# 7. 計算資訊
Write-Host "[7/7] 計算檔案資訊..." -ForegroundColor Yellow
$Hash = (Get-FileHash $msiPath -Algorithm SHA256).Hash.ToLower()
$FileSize = (Get-Item $msiPath).Length
$FileSizeMB = [math]::Round($FileSize / 1MB, 2)

Write-Host ""
Write-Host "=====================================" -ForegroundColor Green
Write-Host "  MSI 打包完成！" -ForegroundColor Green
Write-Host "=====================================" -ForegroundColor Green
Write-Host ""
Write-Host "檔案位置: $msiPath" -ForegroundColor Cyan
Write-Host "檔案大小: $FileSizeMB MB ($FileSize bytes)" -ForegroundColor Cyan
Write-Host "SHA256:   $Hash" -ForegroundColor Cyan
Write-Host ""
Write-Host "安裝位置: C:\Program Files\FeilingClient\" -ForegroundColor Yellow
Write-Host ""

# 儲存資訊
$InfoFile = "target\package-info-msi.txt"
$InfoContent = @"
Windows MSI 安裝程式資訊
版本: $Version
檔案: $msiName
大小: $FileSize bytes ($FileSizeMB MB)
SHA256: $Hash
建立時間: $(Get-Date -Format "yyyy-MM-dd HH:mm:ss")
安裝路徑: C:\Program Files\FeilingClient\
updater 版本: 0.1.0
"@

$InfoContent | Out-File -FilePath $InfoFile -Encoding UTF8
Write-Host "打包資訊已儲存至: $InfoFile" -ForegroundColor Gray
