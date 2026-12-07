param([int]$ParentPid=0,[switch]$Recover,[string]$OriginSid='')
$ErrorActionPreference='Stop'
Set-StrictMode -Version 2
$identity=[Security.Principal.WindowsIdentity]::GetCurrent()
if (!(New-Object Security.Principal.WindowsPrincipal($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Administrator required' }
if (!$Recover -and (!$OriginSid -or $OriginSid -ne $identity.User.Value)) { throw 'Same-account elevation required' }
$root='C:\ProgramData\FeilingClientDesktopTransition'
$install='C:\Program Files\FeilingClient'
$legacy='C:\Program Files\FeilingClient.backup'
$msiActive='C:\ProgramData\FeilingClientMsi\active.json'
$task='FeilingClientDesktopTransitionRecovery'
$utf8=New-Object Text.UTF8Encoding($false)
Add-Type -AssemblyName System.Security
function SafeRelativeName([string]$name) {
    if (!$name -or [IO.Path]::IsPathRooted($name) -or $name -match '[:\\]' -or $name -match '(^|/)\.{1,2}(/|$)' -or $name -match '[\x00-\x1f]' -or $name -match '(^|/)(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|/|$)' -or $name -match '(^/|/$|//|[. ]/|[. ]$)') { throw 'Unsafe payload path' }
}
function ValidateFiles($files) {
    if (!$files -or @($files).Count -gt 256) { throw 'Invalid payload manifest size' }
    $seen=@{}
    foreach ($f in $files) {
        SafeRelativeName $f.name
        if ($seen.ContainsKey($f.name) -or $f.hash -notmatch '^[a-fA-F0-9]{64}$') { throw 'Duplicate file or invalid hash' }
        $seen[$f.name]=$true
    }
    if (!$seen.ContainsKey('FeilingClient.exe') -or !$seen.ContainsKey('updater.exe')) { throw 'Missing canonical executable' }
}
function SelectSource($sources,[string]$product,[string]$cachedHash) {
    $matches=@($sources | Where-Object { $_.productCode -eq $product -and $_.msiHash -eq $cachedHash })
    if ($matches.Count -ne 1) { throw 'Unsupported or ambiguous old product' }
    ValidateFiles $matches[0].files
    return $matches[0]
}
function CheckDesktopIdentity {
    $session=(Get-Process -Id $PID).SessionId
    $desktops=@(Get-CimInstance Win32_Process -Filter "Name='explorer.exe'" | Where-Object { $session -eq 0 -or $_.SessionId -eq $session })
    $owners=@($desktops | ForEach-Object {
        $owner=Invoke-CimMethod -InputObject $_ -MethodName GetOwnerSid
        if ($owner.ReturnValue -ne 0) { throw 'Cannot verify desktop owner' }
        $owner.Sid
    } | Sort-Object -Unique)
    if ($owners.Count -ne 1 -or $owners[0] -ne $OriginSid) { throw 'Original desktop account cannot be verified; alternate-account elevation is not supported' }
    $userRoot=(Get-ItemProperty ('HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\'+$OriginSid)).ProfileImagePath
    $expected=[IO.Path]::GetFullPath((Join-Path ([Environment]::ExpandEnvironmentVariables($userRoot)) 'AppData\Local'))
    if ([IO.Path]::GetFullPath($env:LOCALAPPDATA) -ne $expected) { throw 'Noncanonical user profile refused' }
}
function CheckPrivateRoot {
    NoLinks $root
    $acl=Get-Acl $root
    $owner=$acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
    if ($owner -notin @('S-1-5-18','S-1-5-32-544') -or !$acl.AreAccessRulesProtected) { throw 'Untrusted recovery owner or inheritance' }
    foreach ($rule in $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])) {
        if ($rule.AccessControlType -eq 'Allow' -and $rule.IdentityReference.Value -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted recovery permissions' }
    }
}
function NoLinks([string]$p) {
    while ($p) {
        if ((Test-Path -LiteralPath $p) -and ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Reparse point refused' }
        $p=Split-Path $p -Parent
    }
}
function Private([string]$p) {
    NoLinks $p
    if (Test-Path $p) { throw 'Existing transaction root; inspect before retry' }
    $acl=New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true,$false)
    $acl.SetOwner((New-Object Security.Principal.SecurityIdentifier('S-1-5-32-544')))
    foreach ($sid in @('S-1-5-18','S-1-5-32-544')) {
        $rule=New-Object Security.AccessControl.FileSystemAccessRule((New-Object Security.Principal.SecurityIdentifier($sid)),'FullControl','ContainerInherit,ObjectInherit','None','Allow')
        $acl.AddAccessRule($rule)
    }
    $null=[IO.Directory]::CreateDirectory($p,$acl)
    CheckPrivateRoot
}
function AtomicJson([string]$path,$value) {
    $temp=$path+'.'+[Guid]::NewGuid().ToString('N')+'.tmp'
    $bytes=$utf8.GetBytes(($value | ConvertTo-Json -Depth 8 -Compress))
    $s=[IO.File]::Open($temp,'CreateNew','Write','None')
    try { $s.Write($bytes,0,$bytes.Length); $s.Flush($true) } finally { $s.Dispose() }
    if (Test-Path $path) { [IO.File]::Replace($temp,$path,($temp+'.before')) } else { [IO.File]::Move($temp,$path) }
}
function DurableCopy([string]$from,[string]$to) {
    NoLinks $from; NoLinks $to
    $null=[IO.Directory]::CreateDirectory((Split-Path $to -Parent))
    [IO.File]::Copy($from,$to,$false)
    $s=[IO.File]::Open($to,'Open','Write','Read')
    try { $s.Flush($true) } finally { $s.Dispose() }
    if ((Get-FileHash $from).Hash -ne (Get-FileHash $to).Hash) { throw 'Snapshot mismatch' }
}
function DigestLogin($value) {
    $tuple=@($value.device_id,$value.session_cookie,$value.user_name,$value.remember_me,$value.expires_at)
    $bytes=$utf8.GetBytes(($tuple | ConvertTo-Json -Compress))
    $sha=[Security.Cryptography.SHA256]::Create()
    try { return ([BitConverter]::ToString($sha.ComputeHash($bytes))).Replace('-','') }
    finally { [Array]::Clear($bytes,0,$bytes.Length); $sha.Dispose() }
}
function Decode([string]$path) {
    $b=[IO.File]::ReadAllBytes($path)
    $magic=[Text.Encoding]::ASCII.GetString($b,0,4)
    if ($magic -notin @('FCS1','FCS2')) { throw 'Unknown session envelope' }
    $scope=if ($magic -eq 'FCS1') { 'CurrentUser' } else { 'LocalMachine' }
    $plain=[Security.Cryptography.ProtectedData]::Unprotect($b[4..($b.Length-1)],$null,$scope)
    try { return ($utf8.GetString($plain) | ConvertFrom-Json) } finally { [Array]::Clear($plain,0,$plain.Length) }
}
function InstallerBusy {
    $s=Get-Service msiserver
    return ($s.Status -eq 'Running' -and !$s.CanStop)
}
function StopWriters {
    $s=Get-Service FeilingClientService -ErrorAction SilentlyContinue
    if ($s -and $s.Status -ne 'Stopped') { Stop-Service $s.Name; $s.WaitForStatus('Stopped',[TimeSpan]::FromSeconds(30)) }
    foreach ($name in @('FeilingClient','ndt7-client')) {
        Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $install ($name+'.exe')) } | ForEach-Object {
            # The process may end on its own between the listing and this call (a service process just after
            # the service reports Stopped). That is the wanted outcome, not a failure.
            $writer = $_
            try { Stop-Process -Id $writer.Id -Force -ErrorAction Stop }
            catch { if (Get-Process -Id $writer.Id -ErrorAction SilentlyContinue) { throw } }
            if (!$writer.WaitForExit(30000)) { throw 'Writer still running' }
        }
    }
}
function RunMsi([string]$arguments,[string]$log) {
    $p=Start-Process msiexec.exe -ArgumentList ($arguments+' /qn /norestart /L*v "'+$root+'\'+$log+'"') -PassThru
    $null=$p.Handle
    if (!$p.WaitForExit(180000)) { throw 'MSI pending; recovery must wait' }
    $p.Refresh(); return $p.ExitCode
}
function WaitInner {
    $until=(Get-Date).AddSeconds(150)
    while (((Test-Path $msiActive) -or (InstallerBusy)) -and (Get-Date) -lt $until) { Start-Sleep -Seconds 2 }
    if ((Test-Path $msiActive) -or (InstallerBusy)) { throw 'Inner MSI unresolved; preserve outer backup' }
}
function Healthy($state) {
    $s=Get-CimInstance Win32_Service -Filter "Name='FeilingClientService'"
    $readyPath=Join-Path $state.profile 'service-ready.json'
    if (!$s -or $s.State -ne 'Running' -or $s.PathName -ne '"C:\Program Files\FeilingClient\FeilingClient.exe" --service' -or !(Test-Path $readyPath)) { return $false }
    $ready=Get-Content $readyPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($ready.pid -ne $s.ProcessId -or $ready.version -ne $state.version -or $ready.build -ne $state.build) { return $false }
    foreach ($f in $state.candidateFiles) {
        $path=Join-Path $install $f.name; NoLinks $path
        if ((Get-FileHash $path).Hash -ne $f.hash) { return $false }
    }
    return ((DigestLogin (Decode (Join-Path $state.profile 'session.json'))) -eq $state.loginDigest)
}
function Finish([string]$phase) {
    $state.phase=$phase
    AtomicJson (Join-Path $root 'state.json') $state
    if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) { Unregister-ScheduledTask -TaskName $task -Confirm:$false }
}
function RestoreDesktop {
    WaitInner
    if ($state.phase -eq 'committed') { throw 'Committed transaction cannot roll back' }
    ValidateFiles $state.files
    if ($state.schema -ne 2 -or $state.sid -notmatch '^S-1-5-21-[0-9]+-[0-9]+-[0-9]+-[0-9]+$') { throw 'Invalid recovery identity' }
    $userRoot=(Get-ItemProperty ('HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\'+$state.sid)).ProfileImagePath
    if ($state.profile -ne (Join-Path ([Environment]::ExpandEnvironmentVariables($userRoot)) 'AppData\Local\FeilingClient')) { throw 'Recovery profile does not belong to original account' }
    foreach ($f in $state.files) {
        NoLinks (Join-Path $root ('original\'+$f.name))
        if ((Get-FileHash (Join-Path $root ('original\'+$f.name))).Hash -ne $f.hash) { throw 'Original desktop backup damaged' }
    }
    if ((Get-FileHash (Join-Path $root 'original.msi')).Hash -ne $state.oldMsiHash -or (Get-FileHash (Join-Path $root 'session.encrypted')).Hash -ne $state.sessionHash) { throw 'Original identity/package backup damaged' }
    $state.phase='recovering'; AtomicJson (Join-Path $root 'state.json') $state
    StopWriters
    $installed=@(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Feiling EIS Client' })
    if ($installed.Count -gt 1) { throw 'Ambiguous product' }
    if ($installed.Count -and $installed[0].PSChildName -ne $state.oldProduct) {
        if ((RunMsi ('/x '+$installed[0].PSChildName) 'remove-service.log') -notin @(0,3010)) { throw 'Removal failed' }
    }
    StopWriters
    # Restore the pre-ZIP desktop, not the bridge executable snapshotted by MSI.
    $registered=Test-Path ('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\'+$state.oldProduct)
    $action=if ($registered) { '/fvamus' } else { '/i' }
    if ((RunMsi ($action+' "'+$root+'\original.msi"') 'restore-desktop.log') -notin @(0,3010)) { throw 'Desktop MSI repair failed' }
    StopWriters
    foreach ($f in $state.files) {
        $dest=Join-Path $install $f.name; NoLinks $dest
        $null=[IO.Directory]::CreateDirectory((Split-Path $dest -Parent))
        Copy-Item (Join-Path $root ('original\'+$f.name)) $dest -Force
        if ((Get-FileHash $dest).Hash -ne $f.hash) { throw 'Desktop restore mismatch' }
    }
    Copy-Item (Join-Path $root 'session.encrypted') (Join-Path $state.profile 'session.json') -Force
    if ((Get-FileHash (Join-Path $state.profile 'session.json')).Hash -ne $state.sessionHash) { throw 'Identity restore mismatch' }
    foreach ($item in @(@($state.profile,$state.profileAcl),@((Join-Path $state.profile 'session.json'),$state.sessionAcl))) {
        $acl=Get-Acl $item[0]; $acl.SetSecurityDescriptorSddlForm($item[1]); Set-Acl $item[0] $acl
    }
    Remove-Item 'C:\ProgramData\FeilingClient\service-profile.txt' -Force -ErrorAction SilentlyContinue
    Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' ProfilePath -ErrorAction SilentlyContinue
    Remove-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service' ProfileSecured -ErrorAction SilentlyContinue
    if (Get-Service FeilingClientService -ErrorAction SilentlyContinue) { throw 'Unexpected remaining service' }
    Finish 'desktop-restored'
    Start-ScheduledTask FeilingClientAutoStart -ErrorAction SilentlyContinue
}

if (!$Recover) {
    CheckDesktopIdentity
    if ($ParentPid) { $parent=Get-Process -Id $ParentPid -ErrorAction SilentlyContinue; if ($parent) { $null=$parent.WaitForExit(10000) } }
    if ((Test-Path $msiActive) -or (InstallerBusy)) { throw 'Installer busy' }
    if (Get-Service FeilingClientService -ErrorAction SilentlyContinue) { throw 'Already a service; do not migrate' }
    NoLinks $install; NoLinks $legacy
    $profile=Join-Path $env:LOCALAPPDATA 'FeilingClient'; NoLinks $profile
    $login=Decode (Join-Path $profile 'session.json')
    if (!$login.session_cookie -or [Guid]$login.device_id -eq [Guid]::Empty) { throw 'Existing valid identity required' }
    $source=Join-Path $install 'transition'
    $pins=Get-Content (Join-Path $source 'pins.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($pins.schema -ne 2 -or $pins.version -ne '0.7.38' -or $pins.candidateHash -notmatch '^[a-fA-F0-9]{64}$') { throw 'Invalid transition manifest' }
    ValidateFiles $pins.files
    foreach ($f in $pins.files) {
        $path=Join-Path $install $f.name; NoLinks $path
        if ((Get-FileHash $path).Hash -ne $f.hash) { throw 'Installed transition payload mismatch' }
    }
    $build=Get-Content (Join-Path $install 'service-build.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($build.version -ne $pins.version -or !$build.build) { throw 'Invalid service build identity' }
    if ((Get-FileHash (Join-Path $source 'candidate.msi')).Hash -ne $pins.candidateHash) { throw 'Candidate package mismatch' }
    $products=@(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Feiling EIS Client' })
    if ($products.Count -ne 1) { throw 'Ambiguous old product' }
    $wi=New-Object -ComObject WindowsInstaller.Installer
    $cached=$wi.ProductInfo($products[0].PSChildName,'LocalPackage')
    $oldName=$wi.ProductInfo($products[0].PSChildName,'PackageName')
    if (!$oldName -or $oldName -ne [IO.Path]::GetFileName($oldName)) { throw 'Invalid old package name' }
    $selected=SelectSource $pins.sources $products[0].PSChildName (Get-FileHash $cached).Hash
    foreach ($f in $selected.files) {
        $p=Join-Path $legacy $f.name; NoLinks $p
        if ((Get-FileHash $p).Hash -ne $f.hash) { throw 'Old updater backup incomplete or wrong version' }
    }
    $attempt=Join-Path $profile 'transition-0736.attempted'
    $marker=[IO.File]::Open($attempt,'CreateNew','Write','None')
    try {
        $bytes=$utf8.GetBytes('Consented same-account migration; inspect before retry')
        $marker.Write($bytes,0,$bytes.Length); $marker.Flush($true)
    } finally { $marker.Dispose() }
    Private $root
    foreach ($f in $selected.files) { DurableCopy (Join-Path $legacy $f.name) (Join-Path $root ('original\'+$f.name)) }
    DurableCopy $cached (Join-Path $root 'original.msi')
    if ($oldName -ne 'original.msi') { DurableCopy $cached (Join-Path $root $oldName) }
    DurableCopy (Join-Path $source 'candidate.msi') (Join-Path $root 'candidate.msi')
    DurableCopy (Join-Path $profile 'session.json') (Join-Path $root 'session.encrypted')
    DurableCopy $PSCommandPath (Join-Path $root 'controller.ps1')
    $state=[pscustomobject]@{schema=2;phase='prepared';version=$pins.version;build=$build.build;candidateFiles=$pins.files;profile=$profile;uuid=$login.device_id;loginDigest=(DigestLogin $login);sid=$identity.User.Value;oldProduct=$products[0].PSChildName;oldMsiHash=(Get-FileHash $cached).Hash;sessionHash=(Get-FileHash (Join-Path $root 'session.encrypted')).Hash;profileAcl=(Get-Acl $profile).Sddl;sessionAcl=(Get-Acl (Join-Path $profile 'session.json')).Sddl;files=$selected.files;owner=$PID;ownerStart=(Get-Process -Id $PID).StartTime.ToUniversalTime().Ticks;attempts=0}
    AtomicJson (Join-Path $root 'state.json') $state
    $action=New-ScheduledTaskAction -Execute 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -Argument ('-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "'+$root+'\controller.ps1" -Recover')
    $triggers=@((New-ScheduledTaskTrigger -AtStartup),(New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) -RepetitionInterval (New-TimeSpan -Minutes 1)))
    $settings=New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 10)
    $null=Register-ScheduledTask -TaskName $task -Action $action -Trigger $triggers -Settings $settings -User SYSTEM -RunLevel Highest -Force
    if (!(Get-ScheduledTask $task)) { throw 'Recovery registration failed' }
}
CheckPrivateRoot
$lock=[IO.File]::Open((Join-Path $root 'worker.lock'),'OpenOrCreate','ReadWrite','None')
try {
    $state=Get-Content (Join-Path $root 'state.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($Recover) {
        if ($state.phase -in @('committed','desktop-restored')) { Finish $state.phase; exit 0 }
        $owner=Get-Process -Id $state.owner -ErrorAction SilentlyContinue
        if ($owner -and $owner.StartTime.ToUniversalTime().Ticks -eq $state.ownerStart) { exit 0 }
        if ((Test-Path $msiActive) -or (InstallerBusy)) { exit 0 }
        if ($state.attempts -ge 5) { Disable-ScheduledTask $task | Out-Null; throw 'Recovery limit reached; preserve backups' }
        $state.attempts++; AtomicJson (Join-Path $root 'state.json') $state
        RestoreDesktop
    } else {
        $state.phase='installing'; AtomicJson (Join-Path $root 'state.json') $state
        $code=RunMsi ('/i "'+$root+'\candidate.msi" FEILING_ORIGIN_SID="'+$state.sid+'"') 'migration.log'
        WaitInner
        if ($code -notin @(0,3010)) { throw ('Installer failed '+$code) }
        $state.phase='verifying'; AtomicJson (Join-Path $root 'state.json') $state
        if (!(Healthy $state)) { throw 'Service/login verification failed' }
        Finish 'committed'
        Start-ScheduledTask FeilingClientAutoStart -ErrorAction SilentlyContinue
    }
} catch {
    AtomicJson (Join-Path $root 'error.json') @{phase=$state.phase;utc=[DateTime]::UtcNow.ToString('o');message=$_.Exception.Message}
    if (!$Recover -and !(Test-Path $msiActive) -and !(InstallerBusy)) { RestoreDesktop }
    throw
} finally { $lock.Dispose() }
