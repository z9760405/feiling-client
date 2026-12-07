param([string]$ExpectedUserSid)
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if ($ExpectedUserSid -and $identity.User.Value -ne $ExpectedUserSid) { throw 'Elevation changed Windows user; run setup as the original client user.' }
if (!(New-Object Security.Principal.WindowsPrincipal($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-File',('"'+$PSCommandPath+'"'),'-ExpectedUserSid',$identity.User.Value)
    exit $p.ExitCode
}
if ($identity.User.Value -eq 'S-1-5-18') { throw 'Run setup as the original Windows user, not SYSTEM.' }
if (![Environment]::Is64BitProcess -or $env:SystemDrive -ne 'C:') { throw 'This candidate requires x64 Windows with system drive C:.' }
Add-Type -AssemblyName System.Security
$package = Get-Content (Join-Path $PSScriptRoot 'service-installer.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($package.msi -ne [IO.Path]::GetFileName($package.msi)) { throw 'Invalid package filename' }
$msi = Join-Path $PSScriptRoot $package.msi
if ((Get-FileHash $msi).Hash -ne $package.sha256) { throw 'Installer checksum mismatch' }
$config = 'C:\ProgramData\FeilingClient'
$marker = Join-Path $config 'service-profile.txt'
$registry = 'HKLM:\SOFTWARE\FeilingClient\Service'
$install = 'C:\Program Files\FeilingClient'
$currentProfile = Join-Path $env:LOCALAPPDATA 'FeilingClient'
$hadMarker = Test-Path $marker
$profile = if ($hadMarker) { [IO.File]::ReadAllText($marker).Trim() } else { $currentProfile }
if (![IO.Path]::IsPathRooted($profile) -or (Split-Path $profile -Leaf) -ne 'FeilingClient') { throw 'Invalid service profile' }
function Reject-Links([string]$path) {
    $item = $path
    while ($item) {
        if ((Test-Path -LiteralPath $item) -and ((Get-Item -LiteralPath $item -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Reparse point not allowed: $item" }
        $item = Split-Path $item -Parent
    }
}
Reject-Links $config
Reject-Links $marker
Reject-Links $profile
Reject-Links $install
$session = Join-Path $profile 'session.json'
Reject-Links $session
if (!$hadMarker) {
    # Multiple user profiles must never be mistaken for a fresh device.
    foreach ($p in Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList') {
        $userHome = [Environment]::ExpandEnvironmentVariables((Get-ItemProperty $p.PSPath).ProfileImagePath)
        foreach ($name in @('FeilingClient','feiling-customer-desktop','feiling-client')) {
            $candidate = Join-Path $userHome ('AppData\Local\'+$name+'\session.json')
            if ((Test-Path $candidate) -and $candidate -ne $session) { throw 'Other or legacy user identity exists; select/migrate that profile explicitly.' }
        }
    }
}
function Decode([byte[]]$bytes) {
    if ($bytes.Length -lt 4) { throw 'Session is truncated; refusing to reset identity' }
    $magic = [Text.Encoding]::ASCII.GetString($bytes,0,4)
    if ($magic -eq 'FCS1' -or $magic -eq 'FCS2') {
        $scope = if ($magic -eq 'FCS1') { [Security.Cryptography.DataProtectionScope]::CurrentUser } else { [Security.Cryptography.DataProtectionScope]::LocalMachine }
        $plain = [Security.Cryptography.ProtectedData]::Unprotect($bytes[4..($bytes.Length-1)],$null,$scope)
    } else { $plain = $bytes }
    $value = [Text.Encoding]::UTF8.GetString($plain) | ConvertFrom-Json
    $parsed = [Guid]::Empty
    if (![Guid]::TryParse($value.device_id,[ref]$parsed) -or $parsed -eq [Guid]::Empty) { throw 'Invalid existing UUID; refusing to create another identity' }
    return $value
}
function Protect-Directory([string]$path) {
    New-Item -ItemType Directory -Force $path | Out-Null
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true,$false)
    foreach ($sid in @('S-1-5-18','S-1-5-32-544')) {
        $rule = New-Object Security.AccessControl.FileSystemAccessRule((New-Object Security.Principal.SecurityIdentifier($sid)),'FullControl','ContainerInherit,ObjectInherit','None','Allow')
        $acl.AddAccessRule($rule)
    }
    Set-Acl -LiteralPath $path -AclObject $acl
}
$fresh = !(Test-Path $session)
if ($fresh -and ($hadMarker -or ((Test-Path $profile) -and @(Get-ChildItem $profile -Force).Count -gt 0))) { throw 'Existing profile lacks session; refusing to initialize a new identity' }
if (!$fresh) { $null = Decode ([IO.File]::ReadAllBytes($session)) }
Protect-Directory $config
$lock = [IO.File]::Open((Join-Path $config 'setup.lock'),[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
if (Test-Path (Join-Path $config 'recovery\pending.json')) { $lock.Dispose(); throw 'Pending update recovery must complete before installing or repairing' }
$backup = Join-Path $config ('setup-backup-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $backup | Out-Null
$hadService = [bool](Get-Service FeilingClientService -ErrorAction SilentlyContinue)
$hadUi = @(Get-Process FeilingClient -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $install 'FeilingClient.exe') -and $_.SessionId -ne 0 }).Count -gt 0
$oldAcl = if (Test-Path $profile) { (Get-Acl $profile).Sddl } else { $null }
$oldRegistry = (Get-ItemProperty $registry -ErrorAction SilentlyContinue).ProfilePath
$oldTask = if (Get-ScheduledTask FeilingClientAutoStart -ErrorAction SilentlyContinue) { Export-ScheduledTask FeilingClientAutoStart } else { $null }
$before = $null
$prepared = $false
$installed = $false
function Msi([string]$file,[string]$log,[string]$action='/i') {
    $p = Start-Process msiexec.exe -ArgumentList @($action,('"'+$file+'"'),'/qn','/norestart','REINSTALLMODE=amus','/L*v',('"'+(Join-Path $backup $log)+'"')) -PassThru
    $handle = $p.Handle
    if (!$p.WaitForExit(180000)) {
        Write-Warning 'Windows Installer is still running; waiting before touching rollback files.'
        $p.WaitForExit()
    }
    $p.Refresh()
    if ($p.ExitCode -notin @(0,3010)) { throw "Installer failed with code $($p.ExitCode); see $backup" }
}
try {
    if ($hadService) { Stop-Service FeilingClientService }
    Get-Process FeilingClient -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $install 'FeilingClient.exe') } | Stop-Process
    # Snapshot only after both owners have stopped writing the session.
    if (!$fresh) {
        $bytes = [IO.File]::ReadAllBytes($session)
        $before = Decode $bytes
        [IO.File]::WriteAllBytes((Join-Path $backup 'session-before.bin'),$bytes)
    } else {
        $before = [pscustomobject]@{device_id=[Guid]::NewGuid().ToString();session_cookie=$null;user_name=$null;remember_me=$false;expires_at=$null;mqtt_token=$null;mqtt_host=$null;mqtt_port=$null}
    }
    if ($hadMarker) { Copy-Item $marker (Join-Path $backup 'service-profile.txt') }
    if (Test-Path $install) { Copy-Item $install (Join-Path $backup 'binaries') -Recurse }
    if ($oldTask) { $oldTask | Set-Content (Join-Path $backup 'autostart.xml') -Encoding Unicode }
    $products = @(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.DisplayName -eq 'Feiling EIS Client' })
    if ($products.Count -gt 1) { throw 'Multiple registered products; manual repair required' }
    if ($products.Count -eq 1) {
        $installer = New-Object -ComObject WindowsInstaller.Installer
        $cached = $installer.ProductInfo($products[0].PSChildName,'LocalPackage')
        Copy-Item $cached (Join-Path $backup 'previous.msi')
    }
    $prepared = $true
    Protect-Directory $profile
    $plain = [Text.Encoding]::UTF8.GetBytes(($before | ConvertTo-Json -Compress))
    $protected = [Security.Cryptography.ProtectedData]::Protect($plain,$null,[Security.Cryptography.DataProtectionScope]::LocalMachine)
    $temporary = Join-Path $profile 'setup-session.tmp'
    [IO.File]::WriteAllBytes($temporary,([Text.Encoding]::ASCII.GetBytes('FCS2')+$protected))
    if (Test-Path $session) { [IO.File]::Replace($temporary,$session,(Join-Path $backup 'session-replace.bin')) } else { [IO.File]::Move($temporary,$session) }
    # Remove explicit permissions from credentials, not unrelated cached UI files.
    & icacls.exe $session /reset /Q | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Cannot secure credentials' }
    [IO.File]::WriteAllText($marker,$profile,(New-Object Text.UTF8Encoding($false)))
    New-Item $registry -Force | Out-Null
    Set-ItemProperty $registry ProfilePath $profile
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.OpenDatabase($msi,0)
    $view = $database.OpenView('SELECT `Value` FROM `Property` WHERE `Property`=''ProductCode''')
    $view.Execute()
    $code = $view.Fetch().StringData(1)
    $view.Close()
    if ($products.Count -eq 1 -and $products[0].PSChildName -eq $code) {
        $registeredName = $installer.ProductInfo($code,'PackageName')
        if ($registeredName -ne [IO.Path]::GetFileName($registeredName)) { throw 'Invalid registered package name' }
        $repairSource = Join-Path $backup $registeredName
        Copy-Item $msi $repairSource
        Msi $repairSource 'install.log' '/fvamus'
    }
    else { Msi $msi 'install.log' '/i' }
    $installed = $true
    $deadline = (Get-Date).AddSeconds(45)
    do {
        Start-Sleep -Seconds 1
        $svc = Get-CimInstance Win32_Service -Filter "Name='FeilingClientService'"
        $ready = $null
        if (Test-Path (Join-Path $profile 'service-ready.json')) { $ready = Get-Content (Join-Path $profile 'service-ready.json') -Raw -Encoding UTF8 | ConvertFrom-Json }
    } until (($svc.State -eq 'Running' -and $svc.ProcessId -eq $ready.pid) -or (Get-Date) -gt $deadline)
    $after = Decode ([IO.File]::ReadAllBytes($session))
    if ($svc.State -ne 'Running' -or $svc.ProcessId -ne $ready.pid -or $ready.build -ne $package.build) { throw 'Installed service did not pass readiness' }
    if ($before.device_id -ne $after.device_id -or $before.session_cookie -ne $after.session_cookie) { throw 'Identity/login changed during setup' }
    if ($svc.PathName -ne '"C:\Program Files\FeilingClient\FeilingClient.exe" --service') { throw 'Service path changed' }
    Write-Output "PASS: fresh=$fresh; UUID=$($after.device_id); identity/login preserved; service running; backup=$backup"
    if ((Get-Process -Id $PID).SessionId -ne 0) { Start-Process (Join-Path $install 'FeilingClient.exe') }
} catch {
    $failure = $_
    if ($prepared) {
        Get-Service FeilingClientService -ErrorAction SilentlyContinue | Stop-Service -ErrorAction SilentlyContinue
        if ($installed) { Msi $msi 'remove-rejected.log' '/x' }
        if (!$fresh) { [IO.File]::WriteAllBytes($session,[IO.File]::ReadAllBytes((Join-Path $backup 'session-before.bin'))) }
        elseif (Test-Path $session) { Remove-Item $session }
        if ($hadMarker) { Copy-Item (Join-Path $backup 'service-profile.txt') $marker -Force } else { Remove-Item $marker -ErrorAction SilentlyContinue }
        if ($oldRegistry) { Set-ItemProperty $registry ProfilePath $oldRegistry } else { Remove-ItemProperty $registry ProfilePath -ErrorAction SilentlyContinue }
        if ($installed -and (Test-Path (Join-Path $backup 'previous.msi'))) { Msi (Join-Path $backup 'previous.msi') 'restore-previous.log' '/i' }
        if (Test-Path (Join-Path $backup 'binaries')) { New-Item -ItemType Directory -Force $install | Out-Null; Copy-Item (Join-Path $backup 'binaries\*') $install -Recurse -Force }
        if ($oldAcl) { $acl = Get-Acl $profile; $acl.SetSecurityDescriptorSddlForm($oldAcl); Set-Acl $profile $acl }
        if ($oldTask) { Register-ScheduledTask -TaskName FeilingClientAutoStart -Xml $oldTask -Force | Out-Null }
    }
    if ($hadService) { Start-Service FeilingClientService }
    if ($hadUi -and (Get-ScheduledTask FeilingClientAutoStart -ErrorAction SilentlyContinue)) { Start-ScheduledTask FeilingClientAutoStart }
    throw $failure
} finally { $lock.Dispose() }
