# Embedded by the MSI in a SYSTEM/Administrators-only transaction directory.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
$root = 'C:\ProgramData\FeilingClientMsi'
$transactionRoot = $PSScriptRoot
$id = Split-Path $transactionRoot -Leaf
if ($id -notmatch '^[a-fA-F0-9-]{36}$' -or (Split-Path $transactionRoot -Parent) -ne $root) { throw 'Invalid recovery location' }
if ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -ne 'S-1-5-18') { throw 'SYSTEM required' }
$taskName = 'FeilingClientMsiRecovery-' + $id
$active = Join-Path $root 'active.json'
$install = 'C:\Program Files\FeilingClient'
$config = 'C:\ProgramData\FeilingClient'
$marker = Join-Path $config 'service-profile.txt'
$registry = 'HKLM:\SOFTWARE\FeilingClient\Service'
$expectedServicePath = '"C:\Program Files\FeilingClient\FeilingClient.exe" --service'
$phase = 'validate'
function No-Links([string]$path) {
    if (![IO.Path]::IsPathRooted($path) -or $path -match '(^|[\\/])\.\.([\\/]|$)') { throw 'Invalid path' }
    while ($path) {
        if ((Test-Path -LiteralPath $path) -and ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Linked path refused' }
        $path = Split-Path $path -Parent
    }
}
function Private([string]$path) {
    No-Links $path
    $acl = Get-Acl -LiteralPath $path
    if ($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted owner' }
    foreach ($rule in $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])) {
        if ($rule.AccessControlType -eq 'Allow' -and $rule.IdentityReference.Value -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted ACL' }
    }
}
function Atomic-Json([string]$path,$value) {
    No-Links $path
    $temporary = $path + '.' + [Guid]::NewGuid().ToString('N')
    $bytes = (New-Object Text.UTF8Encoding($false)).GetBytes(($value | ConvertTo-Json -Depth 6 -Compress))
    $f = New-Object IO.FileStream($temporary,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try { $f.Write($bytes,0,$bytes.Length); $f.Flush($true) } finally { $f.Dispose() }
    if (Test-Path $path) { [IO.File]::Replace($temporary,$path,($temporary+'.before')) } else { [IO.File]::Move($temporary,$path) }
}
function Remove-OwnTask {
    # Deleting this task through the ScheduledTasks cmdlets from inside its own run has been seen never to
    # return: the worker then sat there until the task's time limit and the task stayed registered. Hand the
    # deletion to schtasks.exe without waiting for it; a later run that still finds the task asks again.
    try { Start-Process 'C:\Windows\System32\schtasks.exe' -ArgumentList ('/Delete /TN "'+$taskName+'" /F') -WindowStyle Hidden } catch {}
}
function Finish([string]$status) {
    if ($status -eq 'recovered') { Assert-RecoveryPostconditions }
    Atomic-Json (Join-Path $transactionRoot 'outcome.json') @{status=$status;transaction=$id;utc=[DateTime]::UtcNow.ToString('o')}
    if (Test-Path $active) {
        if ((Get-Content $active -Raw -Encoding UTF8 | ConvertFrom-Json).transaction -ne $id) { throw 'Foreign active transaction' }
        Move-Item -LiteralPath $active -Destination (Join-Path $transactionRoot 'completed-active.json')
    }
    Remove-OwnTask
}
function Stop-Writers {
    $s = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
    if ($s) {
        if ($s.PathName -ne $expectedServicePath) { throw 'Unexpected service path' }
        if ($s.State -ne 'Stopped') { Stop-Service FeilingClientService; (Get-Service FeilingClientService).WaitForStatus('Stopped',[TimeSpan]::FromSeconds(40)) }
    }
    foreach ($name in @('FeilingClient','ndt7-client')) {
        Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $install ($name+'.exe')) } | ForEach-Object {
            # The process may end on its own between the listing and this call (a service process just after
            # the service reports Stopped). That is the wanted outcome, not a failure.
            $writer = $_
            try { Stop-Process -Id $writer.Id -Force -ErrorAction Stop }
            catch { if (Get-Process -Id $writer.Id -ErrorAction SilentlyContinue) { throw } }
            if (!$writer.WaitForExit(30000)) { throw 'Client writer still exiting' }
        }
    }
}
function Run-Msi([string]$arguments,[string]$name) {
    $p = Start-Process 'C:\Windows\System32\msiexec.exe' -ArgumentList ($arguments+' /qn /norestart /L*v "'+(Join-Path $transactionRoot ($name+'.log'))+'"') -PassThru
    $null = $p.Handle
    if (!$p.WaitForExit(300000)) { throw 'Installer still running; defer all file changes' }
    if ($p.ExitCode -notin @(0,3010)) { throw ('Recovery installer failed '+$p.ExitCode) }
}
function Registered([string]$product) {
    return $product -and (Test-Path ('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\'+$product))
}
function Remove-OrphanService([int]$TimeoutSeconds=30) {
    if ($state.hadService -isnot [bool]) { throw 'Missing original service ownership' }
    if ($state.hadService) { return }
    if ($state.newProduct -ne $state.oldProduct -and (Registered $state.newProduct)) { throw 'Interrupted product still registered' }
    $orphan = Get-CimInstance Win32_Service -Filter "Name='FeilingClientService'"
    if (!$orphan) { return }
    if ($orphan.PathName -ne $expectedServicePath -or $orphan.StartName -ne 'LocalSystem' -or $orphan.State -ne 'Stopped' -or $orphan.ProcessId -ne 0) { throw 'Untrusted or active orphan service' }
    # Boot-time MSI rollback may remove registration without removing the service.
    # Only a service absent from the protected pre-install snapshot is ours to remove.
    $deleted = Invoke-CimMethod -InputObject $orphan -MethodName Delete
    if ($deleted.ReturnValue -ne 0) { throw 'Orphan service deletion failed' }
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while (Get-CimInstance Win32_Service -Filter "Name='FeilingClientService'") {
        if ([DateTime]::UtcNow -ge $deadline) { throw 'Orphan service deletion still pending' }
        Start-Sleep -Milliseconds 250
    }
}
function Assert-RecoveryPostconditions {
    if ($state.hadService -isnot [bool]) { throw 'Missing original service ownership' }
    $restored = Get-CimInstance Win32_Service -Filter "Name='FeilingClientService'"
    if ($state.hadService) {
        $expectedState = if ($state.oldRunning) { 'Running' } else { 'Stopped' }
        if (!$restored -or $restored.PathName -ne $expectedServicePath -or $restored.State -ne $expectedState) { throw 'Original service state not restored' }
    } elseif ($restored) { throw 'Unexpected residual service' }
    if ($state.newProduct -ne $state.oldProduct -and (Registered $state.newProduct)) { throw 'Interrupted product still registered' }
    if ($state.oldProduct -and !(Registered $state.oldProduct)) { throw 'Original product registration missing' }
    if ($state.hadMarker) {
        if (!(Test-Path $marker) -or [IO.File]::ReadAllText($marker) -ne $state.oldMarker) { throw 'Original profile marker not restored' }
    } elseif (Test-Path $marker) { throw 'Residual profile marker' }
    $value = Get-ItemProperty $registry -Name ProfilePath -ErrorAction SilentlyContinue
    $current = if ($value) { $value.ProfilePath } else { $null }
    if ($current -ne $state.oldRegistry) { throw 'Original profile registration not restored' }
}
Private $root
Private $transactionRoot
No-Links $active
if (!(Test-Path $active)) { Remove-OwnTask; exit 0 }
if ((Get-Content $active -Raw -Encoding UTF8 | ConvertFrom-Json).transaction -ne $id) {
    # This transaction is closed and a later installation owns the journal: this task has nothing left to do.
    if (Test-Path (Join-Path $transactionRoot 'outcome.json')) { Remove-OwnTask; exit 0 }
    throw 'Foreign active transaction'
}
$installerService = Get-Service msiserver
$mutex = New-Object Threading.Mutex($false,'Global\_MSIExecute')
$owned = $false
try {
    try { $owned = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $owned=$true }
    if (!$owned) { exit 0 }
} finally { if ($owned) { $mutex.ReleaseMutex() }; $mutex.Dispose() }
try { $lock = [IO.File]::Open((Join-Path $transactionRoot 'worker.lock'),[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None) }
catch [IO.IOException] { exit 0 }
try {
    $state = Get-Content (Join-Path $transactionRoot 'state.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($state.schema -ne 2 -or !$state.backupComplete -or $state.transaction -ne $id) { throw 'Incomplete recovery state' }
    foreach ($product in @($state.newProduct,$state.oldProduct)) {
        if ($product -and ($product -notmatch '^\{[A-Fa-f0-9-]{36}\}$')) { throw 'Invalid product identifier' }
    }
    No-Links $state.profile
    if ((Split-Path $state.profile -Leaf) -ne 'FeilingClient') { throw 'Invalid profile' }
    $session = Join-Path $state.profile 'session.json'
    No-Links $session
    No-Links $install
    No-Links $marker
    $intent = Test-Path (Join-Path $transactionRoot 'commit-intent.json')
    if ($intent) {
        $service = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
        $readyPath = Join-Path $state.profile 'service-ready.json'
        $ready = if (Test-Path $readyPath) { Get-Content $readyPath -Raw -Encoding UTF8 | ConvertFrom-Json } else { $null }
        $wi = New-Object -ComObject WindowsInstaller.Installer
        if ((Registered $state.newProduct) -and $wi.ProductState($state.newProduct) -eq 5 -and $service -and $ready -and $service.State -eq 'Running' -and $service.PathName -eq $expectedServicePath -and $ready.pid -eq $service.ProcessId -and $ready.build -eq $state.expectedBuild) {
            Finish 'committed'; exit 0
        }
    }
    # Never start a nested/concurrent installer, including during boot-time MSI rollback. Windows Installer
    # stays busy for ten minutes and more after an installation; closing a committed one (above) changes no
    # Client file and starts nothing, so only what follows waits for it.
    if ($installerService.Status -eq 'Running' -and !$installerService.CanStop) { exit 0 }
    if ($intent) {
        # The product is fully registered but its service is not ready at this instant (slow boot, start
        # still pending, or a start that timed out). Undoing a completed install on first sight removes a
        # working Client, so nudge the service and look again on later runs before falling back to recovery.
        if ((Registered $state.newProduct) -and $wi.ProductState($state.newProduct) -eq 5 -and $service -and $service.PathName -eq $expectedServicePath) {
            $waitFile = Join-Path $transactionRoot 'commit-wait.json'
            $waited = if (Test-Path $waitFile) { (Get-Content $waitFile -Raw -Encoding UTF8 | ConvertFrom-Json).count } else { 0 }
            if ($waited -lt 10) {
                Atomic-Json $waitFile @{count=($waited+1);utc=[DateTime]::UtcNow.ToString('o')}
                if ($service.State -eq 'Stopped') { try { Start-Service FeilingClientService } catch {} }
                exit 0
            }
        }
    }
    $phase = 'verify-backups'
    $attemptFile = Join-Path $transactionRoot 'attempt.json'
    $attempt = if (Test-Path $attemptFile) { (Get-Content $attemptFile -Raw -Encoding UTF8 | ConvertFrom-Json).count } else { 0 }
    if ($attempt -ge 5) { Disable-ScheduledTask -TaskName $taskName | Out-Null; throw 'Recovery retry limit reached; retain all backups for repair' }
    Atomic-Json $attemptFile @{count=($attempt+1);utc=[DateTime]::UtcNow.ToString('o')}
    foreach ($entry in $state.files) {
        if ($entry.relative -match '(^[\\/]|:|(^|[\\/])\.\.([\\/]|$))' -or $entry.sha256 -notmatch '^[A-Fa-f0-9]{64}$') { throw 'Invalid backup entry' }
        $source = Join-Path $transactionRoot ('binaries\'+$entry.relative)
        No-Links $source
        if ((Get-FileHash $source).Hash -ne $entry.sha256) { throw 'Binary backup corrupt' }
    }
    if ($state.oldProduct) {
        if (!$state.package -or $state.package.name -ne [IO.Path]::GetFileName($state.package.name)) { throw 'Old package unavailable' }
        $oldMsi = Join-Path $transactionRoot ('package\'+$state.package.name)
        No-Links $oldMsi
        if ((Get-FileHash $oldMsi).Hash -ne $state.package.sha256) { throw 'Package backup corrupt' }
    }
    if (!$state.fresh -and (Get-FileHash (Join-Path $transactionRoot 'original-session.encrypted')).Hash -ne $state.sessionHash) { throw 'Session backup corrupt' }
    $phase = 'restore'
    # The engine can release its mutex between execution checkpoints; recheck
    # the service before stopping any Client writer, not only before msiexec.
    $installerService.Refresh()
    if ($installerService.Status -eq 'Running' -and !$installerService.CanStop) { exit 0 }
    Stop-Writers
    if ($state.newProduct -ne $state.oldProduct -and (Registered $state.newProduct)) { Run-Msi ('/x '+$state.newProduct) 'remove-interrupted' }
    if (!$state.fresh) {
        Copy-Item (Join-Path $transactionRoot 'original-session.encrypted') $session -Force
        if ((Get-FileHash $session).Hash -ne $state.sessionHash) { throw 'Session restore mismatch' }
    }
    if ($state.hadMarker) { [IO.File]::WriteAllText($marker,$state.oldMarker) }
    elseif (Test-Path $marker) { Remove-Item $marker }
    if ($state.oldRegistry) {
        if (!(Test-Path $registry)) { $null = New-Item $registry -Force }
        Set-ItemProperty $registry ProfilePath $state.oldRegistry
    } else { Remove-ItemProperty $registry ProfilePath -ErrorAction SilentlyContinue }
    Remove-ItemProperty $registry ProfileSecured -ErrorAction SilentlyContinue
    if ($state.oldProduct) {
        $action = if (Registered $state.oldProduct) { '/fvamus' } else { '/i' }
        Run-Msi ($action+' "'+$oldMsi+'" FEILING_MSI_RECOVERY_ID='+$id) 'restore-original-package'
    }
    Stop-Writers
    Remove-OrphanService
    foreach ($entry in $state.files) {
        $dest = Join-Path $install $entry.relative
        No-Links $dest
        $null = [IO.Directory]::CreateDirectory((Split-Path $dest -Parent))
        Copy-Item (Join-Path $transactionRoot ('binaries\'+$entry.relative)) $dest -Force
        if ((Get-FileHash $dest).Hash -ne $entry.sha256) { throw 'Restored binary mismatch' }
    }
    foreach ($pair in @(@{path=$state.profile;sddl=$state.oldProfileAcl},@{path=$session;sddl=$state.oldSessionAcl})) {
        if ($pair.sddl -and (Test-Path $pair.path)) { $acl=Get-Acl $pair.path; $acl.SetSecurityDescriptorSddlForm($pair.sddl); Set-Acl $pair.path $acl }
    }
    Ensure-WebViewAccess $state.profile $state.sid
    if ($state.oldTask) { $null=Register-ScheduledTask -TaskName FeilingClientAutoStart -Xml $state.oldTask -Force }
    if ($state.oldRunning) {
        $previous=Get-Content (Join-Path $transactionRoot 'binaries\service-build.json') -Raw -Encoding UTF8 | ConvertFrom-Json
        Start-Service FeilingClientService
        $deadline=[DateTime]::UtcNow.AddSeconds(45)
        do {
            Start-Sleep -Milliseconds 500
            $s=Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
            $ready=$null; $readyPath=Join-Path $state.profile 'service-ready.json'
            if (Test-Path $readyPath) { try { $ready=Get-Content $readyPath -Raw -Encoding UTF8 | ConvertFrom-Json } catch { $ready=$null } }
            $ok=$s -and $ready -and $s.State -eq 'Running' -and $s.PathName -eq $expectedServicePath -and $s.ProcessId -eq $ready.pid -and $ready.build -eq $previous.build
        } until ($ok -or [DateTime]::UtcNow -gt $deadline)
        if (!$ok) { throw 'Restored service not healthy' }
    }
    if ($state.hadUi -and $state.oldTask) { Start-ScheduledTask FeilingClientAutoStart }
    Finish 'recovered'
} catch {
    Atomic-Json (Join-Path $transactionRoot 'recovery-error.json') @{phase=$phase;type=$_.Exception.GetType().FullName;errorId=$_.FullyQualifiedErrorId;line=$_.InvocationInfo.ScriptLineNumber;utc=[DateTime]::UtcNow.ToString('o')}
    exit 1
} finally { $lock.Dispose() }
