function Ensure-WebViewAccess([string]$Profile,[string]$Sid) {
    $identity = New-Object Security.Principal.SecurityIdentifier($Sid)
    $entry = Get-ItemProperty -LiteralPath ('HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\'+$Sid) -ErrorAction Stop
    $expected = Join-Path ([Environment]::ExpandEnvironmentVariables($entry.ProfileImagePath)) 'AppData\Local\FeilingClient'
    if (!$Profile.Equals($expected,[StringComparison]::OrdinalIgnoreCase)) { throw 'WebView profile owner mismatch' }
    $cache = Join-Path $Profile 'WebView2'
    $ancestor = $cache
    while ($ancestor) {
        if ((Test-Path -LiteralPath $ancestor) -and ((Get-Item -LiteralPath $ancestor -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Linked WebView path refused' }
        $ancestor = Split-Path $ancestor -Parent
    }
    # Most service starts need no mutation. Avoid walking a growing browser
    # cache when the owner already has the required inheritable permission.
    if (Test-Path -LiteralPath $cache) {
        $existing = (Get-Acl -LiteralPath $cache).GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
        $allowed = @($existing | Where-Object {
            $_.IdentityReference -eq $identity -and $_.AccessControlType -eq 'Allow' -and
            ($_.FileSystemRights -band [Security.AccessControl.FileSystemRights]::Modify) -eq [Security.AccessControl.FileSystemRights]::Modify -and
            ($_.InheritanceFlags -band [Security.AccessControl.InheritanceFlags]::ContainerInherit) -and
            ($_.InheritanceFlags -band [Security.AccessControl.InheritanceFlags]::ObjectInherit) -and
            $_.PropagationFlags -eq [Security.AccessControl.PropagationFlags]::None
        }).Count -gt 0
        $denied = @($existing | Where-Object {$_.AccessControlType -eq 'Deny'}).Count -gt 0
        if ($allowed -and !$denied) { return }
    }
    # Never recurse through a junction while applying inheritable permissions.
    if (Test-Path -LiteralPath $cache) {
        $pending = New-Object 'Collections.Generic.Queue[string]'
        $pending.Enqueue($cache)
        while ($pending.Count) {
            foreach ($item in Get-ChildItem -LiteralPath $pending.Dequeue() -Force) {
                if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked WebView child refused' }
                if ($item.PSIsContainer) { $pending.Enqueue($item.FullName) }
            }
        }
    } else { $null = [IO.Directory]::CreateDirectory($cache) }
    $acl = Get-Acl -LiteralPath $cache
    $acl.SetAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($identity,'Modify','ContainerInherit,ObjectInherit','None','Allow')))
    Set-Acl -LiteralPath $cache -AclObject $acl
}

function Ensure-ProfileOwner([string]$Profile) {
    # The service profile began as the installing account's own folder, so that account still owns
    # what was already in it, and an owner can always rewrite an item's access rules: it could put
    # itself back and replace the updater that runs with full rights, or read the login file.
    # Hand everything except the browser cache (which that account must keep using) to
    # Administrators and drop whatever rules the old owner left on it. Best effort and never
    # fatal: a failure here must not keep the service from starting or an installation from finishing.
    # Under 'Stop', anything a native program prints to a redirected error stream becomes a terminating error.
    $ErrorActionPreference = 'Continue'
    $trusted = @('S-1-5-18','S-1-5-32-544')
    $icacls = 'C:\Windows\System32\icacls.exe'
    $takeown = 'C:\Windows\System32\takeown.exe'
    $cache = Join-Path $Profile 'WebView2'
    $pending = New-Object 'Collections.Generic.Queue[string]'
    $pending.Enqueue($Profile)
    while ($pending.Count) {
        $path = $pending.Dequeue()
        try {
            $item = Get-Item -LiteralPath $path -Force -ErrorAction Stop
            $link = [bool]($item.Attributes -band [IO.FileAttributes]::ReparsePoint)
            $owner = $null
            try { $owner = (Get-Acl -LiteralPath $path -ErrorAction Stop).GetOwner([Security.Principal.SecurityIdentifier]).Value } catch { }
            # takeown follows links, so a link is left exactly as it is.
            if (!$link -and $owner -notin $trusted) {
                # icacls cannot change the owner of an item whose rules shut SYSTEM out; takeown can.
                & $takeown /F $path /A 2>&1 | Out-Null
                # The profile folder itself already carries the private rules; its contents inherit them.
                if (!$path.Equals($Profile,[StringComparison]::OrdinalIgnoreCase)) { & $icacls $path /reset /L /C /Q 2>&1 | Out-Null }
            }
            # Never walk through a link, and leave the browser cache to its user.
            if ($item.PSIsContainer -and !$link) {
                foreach ($child in Get-ChildItem -LiteralPath $path -Force -ErrorAction SilentlyContinue) {
                    if (!$child.FullName.Equals($cache,[StringComparison]::OrdinalIgnoreCase)) { $pending.Enqueue($child.FullName) }
                }
            }
        } catch { }
    }
}

function Test-ProfileRootPrivate([string]$Profile) {
    # True when the service's data folder itself is an ordinary folder owned by SYSTEM or
    # Administrators whose rules inherit nothing and let nobody else in. The folder sits inside
    # the installing account's own AppData, where that account may rename any folder away and
    # create another under the same name; such a replacement is owned by that account.
    try {
        $item = Get-Item -LiteralPath $Profile -Force -ErrorAction Stop
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $false }
        $acl = Get-Acl -LiteralPath $Profile -ErrorAction Stop
        $trusted = @('S-1-5-18','S-1-5-32-544')
        if ($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin $trusted) { return $false }
        if (!$acl.AreAccessRulesProtected) { return $false }
        foreach ($rule in $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])) {
            if ($rule.AccessControlType -eq 'Allow' -and $rule.IdentityReference.Value -notin $trusted) { return $false }
        }
        return $true
    } catch { return $false }
}
