$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
$root = 'C:\ProgramData\FeilingClientMsi'
$transactionRoot = Join-Path $root $Transaction
$active = Join-Path $root 'active.json'
$config = 'C:\ProgramData\FeilingClient'
$marker = Join-Path $config 'service-profile.txt'
$registry = 'HKLM:\SOFTWARE\FeilingClient\Service'
$install = 'C:\Program Files\FeilingClient'
$exe = Join-Path $install 'FeilingClient.exe'
$servicePath = '"C:\Program Files\FeilingClient\FeilingClient.exe" --service'
$stateFile = Join-Path $transactionRoot 'state.json'
$utf8 = New-Object Text.UTF8Encoding($false)

function Reject-Links([string]$path) {
    if (![IO.Path]::IsPathRooted($path) -or $path -match '(^|[\\/])\.\.([\\/]|$)') { throw 'Invalid absolute path' }
    $item = $path
    while ($item) {
        if ((Test-Path -LiteralPath $item) -and ((Get-Item -LiteralPath $item -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Linked path refused' }
        $item = Split-Path $item -Parent
    }
}
function Private-Acl {
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true,$false)
    foreach ($sid in @('S-1-5-18','S-1-5-32-544')) {
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule((New-Object Security.Principal.SecurityIdentifier($sid)),'FullControl','ContainerInherit,ObjectInherit','None','Allow')))
    }
    return $acl
}
function Assert-Private([string]$path) {
    Reject-Links $path
    $acl = Get-Acl -LiteralPath $path
    $owner = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
    if ($owner -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted transaction owner' }
    foreach ($rule in $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])) {
        if ($rule.AccessControlType -eq 'Allow' -and $rule.IdentityReference.Value -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted transaction ACL' }
    }
}
function Make-Private([string]$path) {
    Reject-Links $path
    if (Test-Path -LiteralPath $path) { Assert-Private $path; return }
    # DirectorySecurity applies on creation, before any credential material exists.
    $null = [IO.Directory]::CreateDirectory($path,(Private-Acl))
    Assert-Private $path
}
function Durable-New([string]$path,[byte[]]$bytes) {
    Reject-Links $path
    $f = New-Object IO.FileStream($path,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try { $f.Write($bytes,0,$bytes.Length); $f.Flush($true) } finally { $f.Dispose() }
}
function Atomic-Text([string]$path,[string]$value) {
    Reject-Links $path
    $temporary = $path + '.msi-' + $Transaction
    Durable-New $temporary ($utf8.GetBytes($value))
    if (Test-Path -LiteralPath $path) { [IO.File]::Replace($temporary,$path,(Join-Path $transactionRoot ('metadata-'+[Guid]::NewGuid().ToString('N')+'.before'))) }
    else { [IO.File]::Move($temporary,$path) }
}
function Value-IfPresent([string]$key,[string]$name) {
    $p = Get-ItemProperty -LiteralPath $key -Name $name -ErrorAction SilentlyContinue
    if ($p) { return $p.$name }
    return $null
}
function Invoke-ServiceConfig([string]$arguments) {
    # Process.Arguments is passed as written; PowerShell 5.1 drops an empty "" argument to a native command.
    $info = New-Object Diagnostics.ProcessStartInfo('C:\Windows\System32\sc.exe',$arguments)
    $info.UseShellExecute = $false; $info.CreateNoWindow = $true
    $process = [Diagnostics.Process]::Start($info)
    if (!$process.WaitForExit(20000)) { try { $process.Kill() } catch {}; throw 'Service configuration timed out' }
    if ($process.ExitCode -ne 0) { throw ('Service configuration failed: ' + $process.ExitCode) }
}
function Test-ServiceRecovery {
    # True when the service has restart-on-failure actions. Windows Installer recreates the old
    # service during a rollback without them, so RestoreMetadata has to know they were there.
    $bytes = [byte[]]@(Value-IfPresent 'HKLM:\SYSTEM\CurrentControlSet\Services\FeilingClientService' 'FailureActions')
    return [bool]($bytes.Length -ge 16 -and [BitConverter]::ToInt32($bytes,12) -gt 0)
}
function Stop-Writers([switch]$ForceService) {
    $script:serviceRecoveryCleared = $false
    $s = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
    if ($s) {
        if ($s.PathName -ne $servicePath) { throw 'Unexpected service executable' }
        if ($s.State -ne 'Stopped') {
            try {
                Stop-Service FeilingClientService -ErrorAction Stop
                (Get-Service FeilingClientService).WaitForStatus('Stopped',[TimeSpan]::FromSeconds(30))
            } catch {
                # 0.7.37 does not answer a stop request while it cannot reach the MQTT broker. Left
                # alone the upgrade fails here and the service stays in StopPending until a restart.
                # Ending the process is safe for its data (the session file is written to a temporary
                # name and renamed), but the service is set to restart 60 seconds after a failure,
                # which would bring the old version back in the middle of the installation. Turn that
                # off first; RestoreMetadata puts it back if the installation is rolled back, and the
                # new package sets it again when it succeeds.
                if (!$ForceService) { throw }
                Invoke-ServiceConfig 'failure FeilingClientService reset= 0 actions= ""'
                $script:serviceRecoveryCleared = $true
            }
        }
    }
    foreach ($processName in @('FeilingClient','ndt7-client')) {
        $expectedPath = Join-Path $install ($processName + '.exe')
        Get-Process $processName -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $expectedPath } | ForEach-Object {
            # The process may end on its own between the listing and this call (a service process just after
            # the service reports Stopped). That is the wanted outcome, not a failure.
            $writer = $_
            try { Stop-Process -Id $writer.Id -Force -ErrorAction Stop }
            catch { if (Get-Process -Id $writer.Id -ErrorAction SilentlyContinue) { throw } }
            if (!$writer.WaitForExit(30000)) { throw 'Client writer still exiting' }
        }
    }
    if ($script:serviceRecoveryCleared) {
        (Get-Service FeilingClientService).WaitForStatus('Stopped',[TimeSpan]::FromSeconds(30))
    }
}
function No-Update([string]$profile) {
    if ((Value-IfPresent $registry 'UpdatePending') -or (Test-Path (Join-Path $config 'recovery\pending.json'))) { throw 'Pending update recovery' }
    # The updater's working copy runs from the profile (service) or from the protected stage (desktop mode).
    $runners = @((Join-Path $profile 'updates\updater-runner.exe'), (Join-Path $config 'update-stage\updater-runner.exe'), (Join-Path $install 'updater.exe'))
    if (@(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and ($_.Path -in $runners) }).Count -gt 0) { throw 'Updater still active' }
}
function Close-PendingDesktopTransition {
    # A desktop-to-service handoff that never finished keeps a recovery task waiting for the very
    # journal being retired. Left enabled, that task would later remove this installation and put
    # the old desktop version back. Its backups stay where they are.
    # The task is registered by desktop-transition\controller.ps1 as FeilingClientDesktopTransitionRecovery.
    # Builds up to r20 looked for "FeilingClientDesktopTransition", which never exists, so the task stayed enabled.
    $transitionRecovery = 'FeilingClientDesktopTransitionRecovery'
    if (Get-ScheduledTask -TaskName $transitionRecovery -ErrorAction SilentlyContinue) {
        $null = Disable-ScheduledTask -TaskName $transitionRecovery
    }
}
function Retire-FinishedRollback {
    # A rollback that put everything back but stopped before its last step leaves the journal
    # active for ever, and every later installation is refused. 0.7.37 did this on any account
    # whose profile path is not ASCII. Retire such a journal only when nothing of the failed
    # installation remains; anything else still needs recovery.
    $refused = 'Previous MSI migration needs recovery'
    $previous = (Get-Content -LiteralPath $active -Raw -Encoding UTF8 | ConvertFrom-Json).transaction
    if ($previous -notmatch '^[A-Fa-f0-9-]{36}$' -or $previous -eq $Transaction) { throw $refused }
    $previousRoot = Join-Path $root $previous
    Reject-Links $previousRoot
    $previousState = Join-Path $previousRoot 'state.json'
    if (!(Test-Path -LiteralPath $previousState) -or (Test-Path -LiteralPath (Join-Path $previousRoot 'commit-intent.json'))) { throw $refused }
    $old = Get-Content -LiteralPath $previousState -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($old.schema -ne 2) { throw $refused }
    # A snapshot that failed before its backups were complete (the old service would not stop, for
    # one) had not changed anything yet and armed no recovery: there is nothing to put back.
    if (!$old.PSObject.Properties['backupComplete'] -or !$old.backupComplete) {
        Close-PendingDesktopTransition
        [IO.File]::Move($active,(Join-Path $previousRoot 'retired-active.json'))
        return
    }
    if ($old.sid -ne $OriginalSid) { throw $refused }
    $oldHome = Value-IfPresent ('HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\'+$OriginalSid) 'ProfileImagePath'
    if (!$oldHome -or !([string]$old.profile).Equals((Join-Path ([Environment]::ExpandEnvironmentVariables($oldHome)) 'AppData\Local\FeilingClient'),[StringComparison]::OrdinalIgnoreCase)) { throw $refused }
    if (Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService') { throw $refused }
    if ((Test-Path -LiteralPath $marker) -or (Value-IfPresent $registry 'ProfilePath')) { throw $refused }
    $registered = @(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Feiling EIS Client' })
    if ($registered.Count -gt 1) { throw $refused }
    $registeredCode = if ($registered.Count) { $registered[0].PSChildName } else { $null }
    if ($registeredCode -ne $old.oldProduct) { throw $refused }
    if ($old.oldProduct -and !(Test-Path -LiteralPath $exe)) { throw $refused }
    Reject-Links $old.profile
    $oldSession = Join-Path $old.profile 'session.json'
    Reject-Links $oldSession
    if (!$old.fresh -and !(Test-Path -LiteralPath $oldSession)) { throw $refused }
    # The steps that rollback never reached.
    if ($old.oldProfileAcl -and (Test-Path -LiteralPath $old.profile)) {
        $acl = Get-Acl -LiteralPath $old.profile; $acl.SetSecurityDescriptorSddlForm($old.oldProfileAcl); Set-Acl -LiteralPath $old.profile -AclObject $acl
    }
    if ($old.oldSessionAcl -and (Test-Path -LiteralPath $oldSession)) {
        $acl = Get-Acl -LiteralPath $oldSession; $acl.SetSecurityDescriptorSddlForm($old.oldSessionAcl); Set-Acl -LiteralPath $oldSession -AclObject $acl
    }
    if ($old.oldTask -and !(Get-ScheduledTask -TaskName FeilingClientAutoStart -ErrorAction SilentlyContinue)) {
        $null = Register-ScheduledTask -TaskName FeilingClientAutoStart -Xml $old.oldTask -Force
    }
    $oldRecovery = 'FeilingClientMsiRecovery-'+$previous
    if (Get-ScheduledTask -TaskName $oldRecovery -ErrorAction SilentlyContinue) {
        $null = Disable-ScheduledTask -TaskName $oldRecovery
        # Disabling does not end a run that has already begun. Left alone, that run (the old
        # version's own recover.ps1) reaches its "stop the service" step after this installation
        # has finished and leaves the new service stopped until the next boot.
        try { Stop-ScheduledTask -TaskName $oldRecovery -ErrorAction Stop } catch {}
        $until = [DateTime]::UtcNow.AddSeconds(20)
        while ((Get-ScheduledTask -TaskName $oldRecovery -ErrorAction SilentlyContinue).State -eq 'Running' -and [DateTime]::UtcNow -lt $until) { Start-Sleep -Milliseconds 500 }
        if ((Get-ScheduledTask -TaskName $oldRecovery -ErrorAction SilentlyContinue).State -eq 'Running') { throw $refused }
    }
    Close-PendingDesktopTransition
    [IO.File]::Move($active,(Join-Path $previousRoot 'retired-active.json'))
}
function Finish-Active([string]$status) {
    Atomic-Text (Join-Path $transactionRoot 'outcome.json') (@{transaction=$Transaction;status=$status;utc=[DateTime]::UtcNow.ToString('o')} | ConvertTo-Json -Compress)
    if (Test-Path $active) {
        $a = Get-Content -LiteralPath $active -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($a.transaction -ne $Transaction) { throw 'Another migration owns journal' }
        Remove-Item -LiteralPath $active -ErrorAction Stop
    }
    $task = 'FeilingClientMsiRecovery-' + $Transaction
    if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) { Unregister-ScheduledTask -TaskName $task -Confirm:$false }
}

try {
    if ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -ne 'S-1-5-18') { throw 'SYSTEM action required' }
    if (![Environment]::Is64BitProcess -or $env:SystemDrive -ne 'C:' -or $env:SystemRoot -ne 'C:\Windows') { throw 'Unsupported installation layout' }
    if ($Phase -eq 'Snapshot') {
        Make-Private $root
        if (Test-Path -LiteralPath $active) { Retire-FinishedRollback }
        Make-Private $transactionRoot
        Reject-Links $install
        Reject-Links $config
        Reject-Links $marker
        $originalHome = Value-IfPresent ('HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\'+$OriginalSid) 'ProfileImagePath'
        if (!$originalHome) { throw 'Original user profile unavailable' }
        $originalHome = [Environment]::ExpandEnvironmentVariables($originalHome)
        $hadMarker = Test-Path -LiteralPath $marker
        $oldRegistry = Value-IfPresent $registry 'ProfilePath'
        $profile = if ($hadMarker) { [IO.File]::ReadAllText($marker).Trim() } else { Join-Path $originalHome 'AppData\Local\FeilingClient' }
        if (!(Split-Path $profile -Leaf).Equals('FeilingClient',[StringComparison]::OrdinalIgnoreCase)) { throw 'Invalid profile basename' }
        Reject-Links $profile
        if ($hadMarker -and $oldRegistry -ne $profile) { throw 'Service profile marker and registry disagree' }
        if (!$hadMarker -and $oldRegistry) { throw 'Incomplete previous service migration' }
        $session = Join-Path $profile 'session.json'
        Reject-Links $session
        if (!$hadMarker) {
            foreach ($entry in Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList') {
                $userHome = [Environment]::ExpandEnvironmentVariables((Get-ItemProperty $entry.PSPath).ProfileImagePath)
                foreach ($name in @('FeilingClient','feiling-customer-desktop','feiling-client')) {
                    $candidate = Join-Path $userHome ('AppData\Local\'+$name+'\session.json')
                    if ((Test-Path -LiteralPath $candidate) -and $candidate -ne $session) { throw 'Another or legacy profile exists; refusing ambiguous identity migration' }
                }
            }
        }
        $fresh = !(Test-Path -LiteralPath $session)
        if ($fresh -and ($hadMarker -or ((Test-Path -LiteralPath $profile) -and @(Get-ChildItem -LiteralPath $profile -Force).Count -gt 0))) { throw 'Existing profile has no readable session; refusing new identity' }
        No-Update $profile
        # Same rule as the service's own start (service-webview-access.ps1): do not adopt a folder that
        # took the place of one this service had already made private.
        if ($hadMarker -and (Value-IfPresent $registry 'ProfileSecured') -eq 1 -and (Test-Path -LiteralPath $profile) -and !(Test-ProfileRootPrivate $profile)) { throw 'Service profile folder replaced' }
        $s = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
        if ($s -and $s.PathName -ne $servicePath) { throw 'Unexpected existing service' }
        $task = Get-ScheduledTask -TaskName FeilingClientAutoStart -ErrorAction SilentlyContinue
        $products = @(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Feiling EIS Client' })
        if ($products.Count -gt 1) { throw 'Ambiguous installed Client packages' }
        $oldProduct = if ($products.Count) { $products[0].PSChildName } else { $null }
        $state = [ordered]@{
            transaction=$Transaction;sid=$OriginalSid;profile=$profile;fresh=$fresh
            schema=2;newProduct=$NewProduct;oldProduct=$oldProduct;expectedBuild=$ExpectedBuild
            hadMarker=$hadMarker;oldMarker=$(if ($hadMarker) { [IO.File]::ReadAllText($marker) } else { $null })
            oldRegistry=$oldRegistry
            oldProfileAcl=$(if (Test-Path $profile) { (Get-Acl $profile).Sddl } else { $null })
            oldSessionAcl=$(if (!$fresh) { (Get-Acl $session).Sddl } else { $null })
            oldTask=$(if ($task) { Export-ScheduledTask -TaskName FeilingClientAutoStart } else { $null })
            hadService=[bool]$s;oldRunning=[bool]($s -and $s.State -eq 'Running')
            hadServiceRecovery=[bool]($s -and (Test-ServiceRecovery))
            hadUi=(@(Get-Process FeilingClient -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe -and $_.SessionId -ne 0 }).Count -gt 0)
        }
        Durable-New $stateFile ($utf8.GetBytes(($state | ConvertTo-Json -Depth 5 -Compress)))
        Durable-New $active ($utf8.GetBytes((@{transaction=$Transaction} | ConvertTo-Json -Compress)))
        try { Stop-Writers -ForceService }
        finally {
            # Recorded even when the stop then fails, so that rollback restores the setting.
            if ($script:serviceRecoveryCleared) {
                $state.serviceRecoveryCleared=$true
                Atomic-Text $stateFile ($state | ConvertTo-Json -Depth 5 -Compress)
            }
        }
        No-Update $profile
        # Capture the actual old package/files before RemoveExistingProducts.
        # Only encrypted session bytes enter the protected recovery directory.
        $files = @()
        if (Test-Path $install) {
            foreach ($file in Get-ChildItem -LiteralPath $install -Recurse -File -Force) {
                Reject-Links $file.FullName
                $relative = $file.FullName.Substring($install.Length+1)
                $destination = Join-Path $transactionRoot ('binaries\'+$relative)
                $null = [IO.Directory]::CreateDirectory((Split-Path $destination -Parent))
                Durable-New $destination ([IO.File]::ReadAllBytes($file.FullName))
                $hash = (Get-FileHash $file.FullName).Hash
                if ((Get-FileHash $destination).Hash -ne $hash) { throw 'Binary backup mismatch' }
                $files += @{relative=$relative;sha256=$hash}
            }
        }
        $package = $null
        if ($oldProduct) {
            $installer = New-Object -ComObject WindowsInstaller.Installer
            $cached = $installer.ProductInfo($oldProduct,'LocalPackage')
            $name = $installer.ProductInfo($oldProduct,'PackageName')
            if (!$name -or $name -ne [IO.Path]::GetFileName($name)) { throw 'Invalid cached package name' }
            Reject-Links $cached
            $null = [IO.Directory]::CreateDirectory((Join-Path $transactionRoot 'package'))
            $saved = Join-Path $transactionRoot ('package\'+$name)
            Durable-New $saved ([IO.File]::ReadAllBytes($cached))
            $hash = (Get-FileHash $cached).Hash
            if ((Get-FileHash $saved).Hash -ne $hash) { throw 'Cached package backup mismatch' }
            $package = @{name=$name;sha256=$hash}
        }
        $sessionHash = $null
        if (!$fresh) {
            Durable-New (Join-Path $transactionRoot 'original-session.encrypted') ([IO.File]::ReadAllBytes($session))
            $sessionHash = (Get-FileHash $session).Hash
            if ((Get-FileHash (Join-Path $transactionRoot 'original-session.encrypted')).Hash -ne $sessionHash) { throw 'Session backup mismatch' }
        }
        $state.files=$files; $state.package=$package; $state.sessionHash=$sessionHash
        $state.backupComplete=$true
        Atomic-Text $stateFile ($state | ConvertTo-Json -Depth 6 -Compress)
        $recoverPath = Join-Path $transactionRoot 'recover.ps1'
        Durable-New $recoverPath ($utf8.GetBytes($RecoverySource))
        # Seen once in eight upgrades on a VM just restored from a checkpoint: one of the three
        # objects below came back empty and the registration was refused, failing the upgrade
        # (nothing had been changed yet; a second run of the installer succeeded). Try twice, and
        # say which piece was missing so the next occurrence can be understood.
        $armError = $null; $firstArmError = $null
        foreach ($attempt in 1,2) {
            try {
                $action = New-ScheduledTaskAction -Execute 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -Argument ('-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "'+$recoverPath+'"')
                $triggers = @((New-ScheduledTaskTrigger -AtStartup),(New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) -RepetitionInterval (New-TimeSpan -Minutes 1)))
                $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 10)
                $missing = @()
                if (!$action) { $missing += 'action' }
                if (!$triggers[0]) { $missing += 'startup trigger' }
                if (!$triggers[1]) { $missing += 'repeating trigger' }
                if (!$settings) { $missing += 'settings' }
                if ($missing.Count) { throw ('empty: ' + ($missing -join ', ')) }
                $null = Register-ScheduledTask -TaskName ('FeilingClientMsiRecovery-'+$Transaction) -Action $action -Trigger $triggers -Settings $settings -User SYSTEM -RunLevel Highest -Force
                $armError = $null
                break
            } catch {
                $armError = 'attempt ' + $attempt + ': ' + $_.Exception.Message + ' [' + $_.FullyQualifiedErrorId + ']'
                if ($attempt -eq 1) { $firstArmError = $armError; Start-Sleep -Seconds 5 }
            }
        }
        if ($armError) { throw ('Recovery task registration failed. ' + $firstArmError + ' ; ' + $armError) }
        # Fail closed before profile mutation and old-product removal if arming failed.
        if (!(Get-ScheduledTask -TaskName ('FeilingClientMsiRecovery-'+$Transaction))) { throw 'Recovery task unavailable' }
        if ($fresh) {
            # A failed fresh installation retains this one identity for retries.
            # This branch is never used for unreadable or existing credentials.
            if (!(Test-Path $profile)) { $null = [IO.Directory]::CreateDirectory($profile,(Private-Acl)) }
            Add-Type -AssemblyName System.Security
            $plain = $utf8.GetBytes((@{device_id=[Guid]::NewGuid().ToString();session_cookie=$null;user_name=$null;remember_me=$false;expires_at=$null;mqtt_token=$null;mqtt_host=$null;mqtt_port=$null} | ConvertTo-Json -Compress))
            $encrypted = [Security.Cryptography.ProtectedData]::Protect($plain,$null,[Security.Cryptography.DataProtectionScope]::LocalMachine)
            Durable-New $session ([Text.Encoding]::ASCII.GetBytes('FCS2')+$encrypted)
            [Array]::Clear($plain,0,$plain.Length)
        }
        exit 37
    }
    Assert-Private $root
    Assert-Private $transactionRoot
    $state = Get-Content -LiteralPath $stateFile -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($state.transaction -ne $Transaction -or $state.sid -ne $OriginalSid) { throw 'Transaction mismatch' }
    $profile = $state.profile
    $session = Join-Path $profile 'session.json'
    Reject-Links $profile
    Reject-Links $session
    Reject-Links $marker
    switch ($Phase) {
        'AuthorizeRecovery' {
            if (!$state.backupComplete -or $state.oldProduct -ne $NewProduct -or (Get-Content $active -Raw -Encoding UTF8 | ConvertFrom-Json).transaction -ne $Transaction) { throw 'Recovery authorization mismatch' }
            $cached = Join-Path $transactionRoot ('package\'+$state.package.name)
            Reject-Links $cached
            if ((Get-FileHash $cached).Hash -ne $state.package.sha256) { throw 'Recovery package integrity failed' }
        }
        'SecureProfile' {
            Stop-Writers
            No-Update $profile
            Set-Acl -LiteralPath $profile -AclObject (Private-Acl)
            Ensure-ProfileOwner $profile
            Ensure-WebViewAccess $profile $state.sid
        }
        'ApplyMetadata' {
            & 'C:\Windows\System32\icacls.exe' $session /reset /Q | Out-Null
            if ($LASTEXITCODE -ne 0) { throw 'Session ACL failed' }
            if (!(Test-Path $config)) { $null = [IO.Directory]::CreateDirectory($config,(Private-Acl)) }
            Assert-Private $config
            Atomic-Text $marker $profile
            # Clean machines have neither the product key nor its Service child.
            # Force creates missing ancestors without replacing existing values.
            if (!(Test-Path -LiteralPath $registry)) { $null = New-Item -Path $registry -Force -ErrorAction Stop }
            Set-ItemProperty $registry ProfilePath $profile
            if (Get-ScheduledTask -TaskName FeilingClientAutoStart -ErrorAction SilentlyContinue) { Unregister-ScheduledTask -TaskName FeilingClientAutoStart -Confirm:$false }
        }
        'StopForRollback' { Stop-Writers }
        'RestoreMetadata' {
            if ($state.hadMarker) { Atomic-Text $marker $state.oldMarker }
            elseif (Test-Path $marker) { Remove-Item -LiteralPath $marker }
            if ($state.oldRegistry) { Set-ItemProperty $registry ProfilePath $state.oldRegistry }
            else { Remove-ItemProperty $registry ProfilePath -ErrorAction SilentlyContinue }
            # The folder's old owner and rules come back below; the service records the state again once it holds.
            Remove-ItemProperty $registry ProfileSecured -ErrorAction SilentlyContinue
            if ($state.oldProfileAcl -and (Test-Path $profile)) {
                $acl = Get-Acl $profile; $acl.SetSecurityDescriptorSddlForm($state.oldProfileAcl); Set-Acl $profile $acl
            }
            if ($state.oldSessionAcl -and (Test-Path $session)) {
                $acl = Get-Acl $session; $acl.SetSecurityDescriptorSddlForm($state.oldSessionAcl); Set-Acl $session $acl
            }
            Ensure-WebViewAccess $profile $state.sid
            if ($state.oldTask) { $null = Register-ScheduledTask -TaskName FeilingClientAutoStart -Xml $state.oldTask -Force }
            # The setting is gone after a rollback whether this installer cleared it (old service that
            # would not stop) or Windows Installer removed and recreated the service (old service that
            # stopped normally). Journals written before hadServiceRecovery existed keep the old rule.
            if (($state.PSObject.Properties['serviceRecoveryCleared'] -and $state.serviceRecoveryCleared) -or
                ($state.PSObject.Properties['hadServiceRecovery'] -and $state.hadServiceRecovery)) {
                # Best effort: a failure here must not stop the rest of the restoration.
                try { Invoke-ServiceConfig 'failure FeilingClientService reset= 86400 actions= restart/60000/restart/60000/restart/60000' } catch {}
            }
            if ($state.oldRunning) { Start-Service FeilingClientService }
            if ($state.hadUi -and $state.oldTask) { Start-ScheduledTask -TaskName FeilingClientAutoStart }
            Finish-Active 'restored'
        }
        'Health' {
            $deadline = [DateTime]::UtcNow.AddSeconds(45)
            $readyPath = Join-Path $profile 'service-ready.json'
            $healthy = $false
            # Running the package that is already installed changes no component, so Windows Installer
            # skips its own service start and nothing restarts the service the snapshot stopped.
            $s = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
            if ($state.oldProduct -eq $state.newProduct -and $s -and $s.PathName -eq $servicePath -and $s.State -eq 'Stopped') {
                Start-Service FeilingClientService
                $deadline = [DateTime]::UtcNow.AddSeconds(45)
            }
            do {
                $s = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
                $ready = $null
                if (Test-Path $readyPath) {
                    try { $ready = Get-Content $readyPath -Raw -Encoding UTF8 | ConvertFrom-Json } catch { $ready = $null }
                }
                $healthy = $s -and $ready -and $s.State -eq 'Running' -and $s.PathName -eq $servicePath -and $s.ProcessId -eq $ready.pid -and $ready.build -eq $ExpectedBuild
                if (!$healthy) { Start-Sleep -Milliseconds 500 }
            } until ($healthy -or [DateTime]::UtcNow -gt $deadline)
            if (!$healthy) { throw 'Service readiness did not match installed build/PID' }
        }
        'Commit' {
            # A commit custom action is still inside MSI. The independent worker
            # confirms product registration/readiness after MSI releases its lock.
            Atomic-Text (Join-Path $transactionRoot 'commit-intent.json') (@{transaction=$Transaction;utc=[DateTime]::UtcNow.ToString('o')} | ConvertTo-Json -Compress)
        }
        default { throw 'Unknown transaction phase' }
    }
    exit 37
} catch {
    # Only phase/type are persisted; never serialize the exception or credentials.
    if (Test-Path -LiteralPath $transactionRoot) {
        try {
            Assert-Private $transactionRoot
            Atomic-Text (Join-Path $transactionRoot 'failure.json') (@{phase=$Phase;exceptionType=$_.Exception.GetType().FullName;line=$_.InvocationInfo.ScriptLineNumber;errorId=$_.FullyQualifiedErrorId;utc=[DateTime]::UtcNow.ToString('o')} | ConvertTo-Json -Compress)
        } catch {}
    }
    exit 1
}
