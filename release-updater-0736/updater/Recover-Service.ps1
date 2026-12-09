param([switch]$Register,[switch]$CompatibilityCheck,[string]$ValidationFixture,[switch]$RestoreFixture)
$ErrorActionPreference = 'Stop'
if ($RestoreFixture -and !$ValidationFixture) { throw 'RestoreFixture requires a guarded temporary fixture' }
function Read-Json([string]$path) {
    Add-Type -AssemblyName System.Web.Extensions
    $parser = New-Object System.Web.Script.Serialization.JavaScriptSerializer
    $parser.MaxJsonLength = 16777216
    return $parser.DeserializeObject([IO.File]::ReadAllText($path))
}
function File-Hash([string]$path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($path)
    try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','') }
    finally { $stream.Close();$sha.Clear() }
}
function Recovery-Task($scheduler,[string]$script) {
    $task=$scheduler.NewTask(0)
    $task.Principal.UserId='SYSTEM';$task.Principal.LogonType=5;$task.Principal.RunLevel=1
    $task.Settings.StartWhenAvailable=$true
    $task.Settings.DisallowStartIfOnBatteries=$false
    $task.Settings.StopIfGoingOnBatteries=$false
    $task.Settings.MultipleInstances=2
    $task.Settings.ExecutionTimeLimit='PT3M'
    $startup=$task.Triggers.Create(8);$startup.Enabled=$true
    $repeat=$task.Triggers.Create(1)
    $repeat.StartBoundary=(Get-Date).AddMinutes(1).ToString('yyyy-MM-ddTHH:mm:ss')
    $repeat.Repetition.Interval='PT1M';$repeat.Enabled=$true
    $action=$task.Actions.Create(0)
    $action.Path='C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe'
    $action.Arguments='-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "'+$script+'"'
    return $task
}
if ($CompatibilityCheck) {
    if ($env:COMPUTERNAME -ne 'USER-PC') { throw 'Guest-only compatibility check' }
    $fixture=[IO.Path]::GetTempFileName()
    try {
        [IO.File]::WriteAllText($fixture,'{"schema":1,"files":{"FeilingClient.exe":"abc"},"previous":{"build":"fixture"}}')
        $state=Read-Json $fixture
        if ($state.schema -ne 1 -or !$state.files.ContainsKey('FeilingClient.exe') -or $state.previous.build -ne 'fixture') { throw 'JSON failed' }
        if ((File-Hash $fixture) -notmatch '^[0-9A-F]{64}$') { throw 'SHA256 failed' }
        $scheduler=New-Object -ComObject Schedule.Service;$scheduler.Connect()
        $definition=Recovery-Task $scheduler $MyInvocation.MyCommand.Path
        if ($definition.Triggers.Count -ne 2 -or $definition.Settings.MultipleInstances -ne 2) { throw 'Task definition failed' }
        if (!(Get-WmiObject Win32_OperatingSystem)) { throw 'WMI failed' }
        'PASS: PS2 JSON, SHA256, WMI and recovery task definition; no task registered or service changed'
    } finally { Remove-Item -LiteralPath $fixture -Force }
    exit 0
}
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
function Backup-Entries($state,[string]$backup) {
    if ($state.schema -ne 1 -or $state.transaction -notmatch '^transaction-[A-Za-z0-9]+$') { throw 'Invalid recovery journal' }
    if ($state.phase -ne 'prepared') { throw 'Unknown transaction phase' }
    if (!($state.files -is [System.Collections.IDictionary])) { throw 'Invalid file manifest' }
    $entries = @($state.files.Keys | ForEach-Object { New-Object PSObject -Property @{Name=$_;Value=$state.files[$_]} })
    foreach ($required in @('FeilingClient.exe','updater.exe','WebView2Loader.dll','service-build.json')) {
        if (!$state.files.ContainsKey($required)) { throw 'Missing required backup file' }
    }
    No-Links $backup
    foreach ($entry in $entries) {
        if ($entry.Name -match '(^[\\/]|:|(^|[\\/])\.\.([\\/]|$))' -or $entry.Value -notmatch '^[0-9a-fA-F]{64}$') { throw 'Invalid backup entry' }
        $source = Join-Path $backup $entry.Name
        No-Links $source
        if ((File-Hash $source) -ne $entry.Value) { throw ('Backup hash mismatch: '+$entry.Name) }
    }
    return $entries
}
function Restore-BackupFiles($state,$entries,[string]$backup,[string]$target) {
    No-Links $target
    foreach ($entry in $entries) {
        $dest = Join-Path $target $entry.Name
        No-Links $dest
        if ((Test-Path -LiteralPath $dest) -and (File-Hash $dest) -eq $entry.Value) { continue }
        New-Item -ItemType Directory -Force (Split-Path $dest -Parent) | Out-Null
        Copy-Item -LiteralPath (Join-Path $backup $entry.Name) -Destination $dest -Force
        if ((File-Hash $dest) -ne $entry.Value) { throw 'Restored hash mismatch' }
    }
    # No recursive deletion: only remove extra files after all originals are restored.
    foreach ($file in Get-ChildItem -LiteralPath $target -Recurse | Where-Object { !$_.PSIsContainer }) {
        No-Links $file.FullName
        $relative = $file.FullName.Substring($target.Length+1).Replace('\','/')
        if (!$state.files.ContainsKey($relative)) { Remove-Item -LiteralPath $file.FullName -Force }
    }
}
if ($ValidationFixture) {
    if ($env:COMPUTERNAME -ne 'USER-PC' -or $Register) { throw 'Guest validation only' }
    $fixturePath=[IO.Path]::GetFullPath($ValidationFixture)
    $tempRoot=[IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')+'\FeilingRecoveryValidation-'
    if (!$fixturePath.StartsWith($tempRoot,[StringComparison]::OrdinalIgnoreCase)) { throw 'Temporary fixture path required' }
    No-Links $fixturePath
    $fixtureState=Read-Json (Join-Path $fixturePath 'pending.json')
    $fixtureBackup=Join-Path $fixturePath 'backup'
    $fixtureEntries=@(Backup-Entries $fixtureState $fixtureBackup)
    if ($RestoreFixture) {
        $fixtureTarget=Join-Path $fixturePath 'target'
        if (!(Test-Path -LiteralPath $fixtureTarget)) { throw 'Fixture target missing' }
        Restore-BackupFiles $fixtureState $fixtureEntries $fixtureBackup $fixtureTarget
        Write-Output 'FIXTURE FILE RESTORE PASS: no installed service or profile touched'
        return
    }
    Write-Output 'VALIDATION PASS: no live files or services touched'
    return
}
No-Links $homeDir
if ($Register) {
    $scheduler=New-Object -ComObject Schedule.Service;$scheduler.Connect()
    $task=Recovery-Task $scheduler $MyInvocation.MyCommand.Path
    $scheduler.GetFolder('\').RegisterTaskDefinition('FeilingClientUpdateRecovery',$task,6,'SYSTEM',$null,5) | Out-Null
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
    $state = Read-Json $journal
    if ($state.schema -ne 1 -or $state.transaction -notmatch '^transaction-[A-Za-z0-9]+$') { throw 'Invalid recovery journal' }
    $transaction = Join-Path $homeDir $state.transaction
    $backup = Join-Path $transaction 'backup'
    No-Links $backup
    if ($state.phase -eq 'committed') {
        Move-Item -LiteralPath $journal -Destination (Join-Path $transaction 'committed.json') -Force
        Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' UpdatePending -ErrorAction SilentlyContinue
        exit 0
    }
    # Verify the entire immutable backup before changing anything in the live tree.
    $entries = @(Backup-Entries $state $backup)
    No-Links $target
    $profile = [IO.File]::ReadAllText((Join-Path $root 'service-profile.txt')).Trim()
    No-Links $profile
    if (!(Test-Path (Join-Path $profile 'session.json'))) { throw 'Existing identity missing; refusing to initialize one' }
    $service = Get-Service FeilingClientService
    if ($service.Status -ne 'Stopped') { Stop-Service FeilingClientService; $service.WaitForStatus('Stopped',[TimeSpan]::FromSeconds(45)) }
    Get-Process FeilingClient -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $target 'FeilingClient.exe') } | Stop-Process -Force -Confirm:$false
    Restore-BackupFiles $state $entries $backup $target
    Remove-Item (Join-Path $profile 'service-ready.json') -Force -ErrorAction SilentlyContinue
    Start-Service FeilingClientService
    $deadline = (Get-Date).AddSeconds(40)
    do {
        Start-Sleep -Milliseconds 500
        $live = Get-WmiObject Win32_Service -Filter "Name='FeilingClientService'"
        $ready = $null
        if (Test-Path (Join-Path $profile 'service-ready.json')) { $ready = Read-Json (Join-Path $profile 'service-ready.json') }
    } until (($live.State -eq 'Running' -and $ready.pid -eq $live.ProcessId) -or (Get-Date) -gt $deadline)
    if ($live.State -ne 'Running' -or $ready.pid -ne $live.ProcessId -or $ready.build -ne $state.previous.build) { throw 'Restored service failed readiness' }
    Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.DisplayName -eq 'Feiling EIS Client' } | ForEach-Object { Set-ItemProperty $_.PSPath DisplayVersion $state.previous.version }
    Move-Item -LiteralPath $journal -Destination (Join-Path $transaction 'recovered.json') -Force
    Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' UpdatePending -ErrorAction SilentlyContinue
    if ($state.had_ui) {
        try { $scheduler=New-Object -ComObject Schedule.Service;$scheduler.Connect();$null=$scheduler.GetFolder('\').GetTask('FeilingClientAutoStart').Run($null) } catch { }
    }
    Write-Output 'RECOVERY PASS: previous files and service restored; credentials untouched'
} catch {
    $message = [DateTime]::UtcNow.ToString('o')+' '+$_.Exception.Message
    Add-Content -LiteralPath (Join-Path $homeDir 'recovery.log') -Value $message
    Write-Error $message -ErrorAction Continue
    exit 1
} finally { $lock.Dispose() }
