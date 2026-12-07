param([switch]$Register)
$ErrorActionPreference = 'Stop'
$root = 'C:\ProgramData\FeilingClient'
$homeDir = Join-Path $root 'recovery'
$journal = Join-Path $homeDir 'pending.json'
$target = 'C:\Program Files\FeilingClient'
function No-Links([string]$path) {
    while ($path) {
        if ((Test-Path -LiteralPath $path) -and ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Reparse point rejected' }
        $path = Split-Path $path -Parent
    }
}
No-Links $homeDir
if ($Register) {
    $action = New-ScheduledTaskAction -Execute 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -Argument ('-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "'+$PSCommandPath+'"')
    $startup = New-ScheduledTaskTrigger -AtStartup
    $repeat = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) -RepetitionInterval (New-TimeSpan -Minutes 1)
    $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 3)
    Register-ScheduledTask -TaskName FeilingClientUpdateRecovery -Action $action -Trigger @($startup,$repeat) -Settings $settings -User 'SYSTEM' -RunLevel Highest -Force | Out-Null
    exit 0
}
try { $lock = [IO.File]::Open((Join-Path $root 'setup.lock'),[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None) }
catch [IO.IOException] { exit 0 }
try {
    if (!(Test-Path -LiteralPath $journal)) {
        Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' UpdatePending -ErrorAction SilentlyContinue
        exit 0
    }
    No-Links $journal
    $state = Get-Content -LiteralPath $journal -Raw | ConvertFrom-Json
    if ($state.schema -ne 1 -or $state.transaction -notmatch '^transaction-[A-Za-z0-9]+$') { throw 'Invalid recovery journal' }
    $transaction = Join-Path $homeDir $state.transaction
    $backup = Join-Path $transaction 'backup'
    No-Links $backup
    if ($state.phase -eq 'committed') {
        Move-Item -LiteralPath $journal -Destination (Join-Path $transaction 'committed.json') -Force
        Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' UpdatePending -ErrorAction SilentlyContinue
        exit 0
    }
    if ($state.phase -ne 'prepared') { throw 'Unknown transaction phase' }
    $entries = @($state.files.PSObject.Properties)
    if ($entries.Count -lt 3) { throw 'Incomplete recovery manifest' }
    foreach ($required in @('FeilingClient.exe','updater.exe','WebView2Loader.dll','service-build.json')) {
        if (!$state.files.PSObject.Properties[$required]) { throw 'Missing required backup file' }
    }
    # Verify the entire immutable backup before changing anything in the live tree.
    foreach ($entry in $entries) {
        if ($entry.Name -match '(^[\\/]|:|(^|[\\/])\.\.([\\/]|$))' -or $entry.Value -notmatch '^[0-9a-fA-F]{64}$') { throw 'Invalid backup entry' }
        $source = Join-Path $backup $entry.Name
        No-Links $source
        if ((Get-FileHash -LiteralPath $source).Hash -ne $entry.Value) { throw ('Backup hash mismatch: '+$entry.Name) }
    }
    No-Links $target
    $profile = [IO.File]::ReadAllText((Join-Path $root 'service-profile.txt')).Trim()
    No-Links $profile
    if (!(Test-Path (Join-Path $profile 'session.json'))) { throw 'Existing identity missing; refusing to initialize one' }
    $service = Get-Service FeilingClientService
    if ($service.Status -ne 'Stopped') { Stop-Service FeilingClientService; $service.WaitForStatus('Stopped',[TimeSpan]::FromSeconds(45)) }
    Get-Process FeilingClient -ErrorAction SilentlyContinue | Where-Object Path -eq (Join-Path $target 'FeilingClient.exe') | Stop-Process -Force -Confirm:$false
    foreach ($entry in $entries) {
        $dest = Join-Path $target $entry.Name
        No-Links $dest
        if ((Test-Path -LiteralPath $dest) -and (Get-FileHash -LiteralPath $dest).Hash -eq $entry.Value) { continue }
        New-Item -ItemType Directory -Force (Split-Path $dest -Parent) | Out-Null
        Copy-Item -LiteralPath (Join-Path $backup $entry.Name) -Destination $dest -Force
        if ((Get-FileHash -LiteralPath $dest).Hash -ne $entry.Value) { throw 'Restored hash mismatch' }
    }
    # No recursive deletion: only remove extra files after all originals are restored.
    foreach ($file in Get-ChildItem -LiteralPath $target -Recurse -File) {
        No-Links $file.FullName
        $relative = $file.FullName.Substring($target.Length+1).Replace('\','/')
        if (!$state.files.PSObject.Properties[$relative]) { Remove-Item -LiteralPath $file.FullName -Force }
    }
    Remove-Item (Join-Path $profile 'service-ready.json') -Force -ErrorAction SilentlyContinue
    Start-Service FeilingClientService
    $deadline = (Get-Date).AddSeconds(40)
    do {
        Start-Sleep -Milliseconds 500
        $live = Get-CimInstance Win32_Service -Filter "Name='FeilingClientService'"
        $ready = $null
        if (Test-Path (Join-Path $profile 'service-ready.json')) { $ready = Get-Content (Join-Path $profile 'service-ready.json') -Raw | ConvertFrom-Json }
    } until (($live.State -eq 'Running' -and $ready.pid -eq $live.ProcessId) -or (Get-Date) -gt $deadline)
    if ($live.State -ne 'Running' -or $ready.pid -ne $live.ProcessId -or $ready.build -ne $state.previous.build) { throw 'Restored service failed readiness' }
    Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object DisplayName -eq 'Feiling EIS Client' | ForEach-Object { Set-ItemProperty $_.PSPath DisplayVersion $state.previous.version }
    Move-Item -LiteralPath $journal -Destination (Join-Path $transaction 'recovered.json') -Force
    Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' UpdatePending -ErrorAction SilentlyContinue
    if ($state.had_ui) { Start-ScheduledTask FeilingClientAutoStart -ErrorAction SilentlyContinue }
    Write-Output 'RECOVERY PASS: previous files and service restored; credentials untouched'
} catch {
    $message = [DateTime]::UtcNow.ToString('o')+' '+$_.Exception.Message
    Add-Content -LiteralPath (Join-Path $homeDir 'recovery.log') -Value $message
    Write-Error $message -ErrorAction Continue
    exit 1
} finally { $lock.Dispose() }
