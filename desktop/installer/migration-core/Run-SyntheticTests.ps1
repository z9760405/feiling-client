$ErrorActionPreference = 'Stop'
# Set FEILING_SYNTHETIC_TEST_HOST to the name of the dedicated test machine before running.
if (-not $env:FEILING_SYNTHETIC_TEST_HOST -or $env:COMPUTERNAME -ne $env:FEILING_SYNTHETIC_TEST_HOST) { throw 'Unexpected synthetic test host' }
function Snapshot {
    $service = Get-CimInstance Win32_Service | Where-Object Name -eq 'FeilingClientService'
    $profile = (Get-ItemProperty 'HKLM:\SOFTWARE\FeilingClient\Service').ProfilePath
    [pscustomobject]@{
        ServiceState = $service.State
        ServicePid = $service.ProcessId
        ServicePath = $service.PathName
        ProfilePath = $profile
        MainHash = (Get-FileHash 'C:\Program Files\FeilingClient\FeilingClient.exe').Hash
        UpdaterHash = (Get-FileHash 'C:\Program Files\FeilingClient\updater.exe').Hash
        SessionHash = (Get-FileHash (Join-Path $profile 'session.json')).Hash
        Antivirus = (Get-Service AcronisActiveProtectionService).Status.ToString()
    }
}
$before = Snapshot
if ($before.ServiceState -ne 'Running' -or $before.Antivirus -ne 'Running') { throw 'Baseline not ready' }
$exe = Join-Path $PSScriptRoot 'migration-tests.exe'
$exit = -1
try {
    & $exe --test-threads=1 2>&1 | Tee-Object -FilePath (Join-Path $PSScriptRoot 'tests.log')
    $exit = $LASTEXITCODE
} finally {
    $after = Snapshot
    $same = ($before | ConvertTo-Json -Compress) -eq ($after | ConvertTo-Json -Compress)
    [pscustomobject]@{
        TestExit=$exit
        ClientBaselineUnchanged=$same
        Before=$before
        After=$after
    } | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $PSScriptRoot 'result.json') -Encoding UTF8
    Get-Content (Join-Path $PSScriptRoot 'result.json')
}
if (!$same -or $exit -ne 0) { throw 'Synthetic tests or baseline failed; inspect evidence' }
