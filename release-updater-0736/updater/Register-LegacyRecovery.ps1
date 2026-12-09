$ErrorActionPreference = 'Stop'
try {
$os = Get-WmiObject Win32_OperatingSystem
if ($os.Version -ne '6.1.7601' -or $os.ProductType -ne 1) { throw 'Only Windows 7 SP1 workstation is supported' }
if (Test-Path 'C:\ProgramData\FeilingClient\service-profile.txt') { throw 'Service-managed installation must use its own updater' }
$root = 'C:\Program Files\FeilingClient.legacy-recovery'
if ($MyInvocation.MyCommand.Path -ne ($root + '\Register-Recovery.ps1')) { throw 'Unexpected recovery location' }
$scheduler = New-Object -ComObject 'Schedule.Service'
$scheduler.Connect()
$task = $scheduler.NewTask(0)
$task.RegistrationInfo.Description = 'Feiling Win7 update recovery'
$task.Principal.UserId = 'S-1-5-18'
$task.Principal.LogonType = 5
$task.Principal.RunLevel = 1
$task.Settings.Enabled = $true
$task.Settings.StartWhenAvailable = $true
$task.Settings.DisallowStartIfOnBatteries = $false
$task.Settings.StopIfGoingOnBatteries = $false
$task.Settings.MultipleInstances = 2
$task.Settings.ExecutionTimeLimit = 'PT10M'
$boot = $task.Triggers.Create(8)
$boot.Enabled = $true
$timer = $task.Triggers.Create(1)
$timer.StartBoundary = (Get-Date).AddMinutes(1).ToString('yyyy-MM-ddTHH:mm:ss')
$timer.Repetition.Interval = 'PT1M'
$timer.Enabled = $true
$action = $task.Actions.Create(0)
$action.Path = $root + '\recovery.exe'
$action.Arguments = '--recover-legacy'
$folder = $scheduler.GetFolder('\')
$registered = $folder.RegisterTaskDefinition('FeilingClientWin7LegacyRecovery', $task, 6, 'SYSTEM', $null, 5)
if ($null -eq $registered) { throw 'Recovery task registration failed' }
$verified = $folder.GetTask('FeilingClientWin7LegacyRecovery')
if (!$verified.Enabled -or $verified.Definition.Actions.Item(1).Path -ne ($root+'\recovery.exe') -or $verified.Definition.Actions.Item(1).Arguments -ne '--recover-legacy' -or $verified.Definition.Triggers.Count -ne 2) { throw 'Registered task verification failed' }
Write-Output 'FEILING_LEGACY_RECOVERY_REGISTERED_V1'
exit 0
} catch {
 [Console]::Error.WriteLine($_.Exception.Message)
 exit 1
}
