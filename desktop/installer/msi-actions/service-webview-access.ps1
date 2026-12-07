function Ensure-ServiceWebViewAccess {
    if ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -ne 'S-1-5-18') { throw 'SYSTEM required' }
    $config = 'C:\ProgramData\FeilingClient'
    $marker = Join-Path $config 'service-profile.txt'
    foreach ($path in @($config,$marker)) {
        $item = Get-Item -LiteralPath $path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked service configuration' }
        $acl = Get-Acl -LiteralPath $path
        if ($acl.GetOwner([Security.Principal.SecurityIdentifier]).Value -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted service configuration owner' }
        foreach ($rule in $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])) {
            if ($rule.AccessControlType -eq 'Allow' -and $rule.IdentityReference.Value -notin @('S-1-5-18','S-1-5-32-544')) { throw 'Untrusted service configuration access' }
        }
    }
    $profile = [IO.File]::ReadAllText($marker).Trim()
    $registered = (Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\FeilingClient\Service').ProfilePath
    if ($profile -ne $registered) { throw 'Service profile mismatch' }
    $owners = @(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList' | Where-Object {
        if ($_.PSChildName -notmatch '^S-1-5-21-[0-9-]+$') { return $false }
        $entry = Get-ItemProperty -LiteralPath $_.PSPath
        $expected = Join-Path ([Environment]::ExpandEnvironmentVariables($entry.ProfileImagePath)) 'AppData\Local\FeilingClient'
        return $expected.Equals($profile,[StringComparison]::OrdinalIgnoreCase)
    })
    if ($owners.Count -ne 1) { throw 'Ambiguous service profile owner' }
    # Once this service has seen its data folder owned by Administrators and closed to everyone
    # else, it records that (in a key only administrators can write). From then on a folder at
    # the same path that is not in that state has been put there by the installing account in
    # place of the real one: refuse it before anything in it is read or taken over. Taking
    # ownership first would make a planted folder look like the real one.
    $key = 'HKLM:\SOFTWARE\FeilingClient\Service'
    $secured = (Get-ItemProperty -LiteralPath $key).PSObject.Properties['ProfileSecured']
    $secured = $secured -and $secured.Value -eq 1
    if ($secured -and !(Test-ProfileRootPrivate $profile)) { throw 'Service profile folder replaced' }
    Ensure-ProfileOwner $profile
    Ensure-WebViewAccess $profile $owners[0].PSChildName
    # First start after an installation or after an update from a version that left the folder
    # owned by the installing account: record the state only when it is actually reached.
    if (!$secured -and (Test-ProfileRootPrivate $profile)) {
        try { Set-ItemProperty -LiteralPath $key -Name ProfileSecured -Value 1 -Type DWord -ErrorAction Stop } catch { }
    }
}
