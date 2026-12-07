param([Parameter(Mandatory=$true)][string]$Controller)
$ErrorActionPreference='Stop'
$tokens=$null; $errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile($Controller,[ref]$tokens,[ref]$errors)
if ($errors.Count) { throw 'Controller parse failure' }
$readonlyNames=@(Get-Variable | Where-Object { $_.Options -band ([Management.Automation.ScopedItemOptions]::ReadOnly -bor [Management.Automation.ScopedItemOptions]::Constant) } | Select-Object -ExpandProperty Name)
foreach ($node in $ast.FindAll({param($n) $n -is [Management.Automation.Language.AssignmentStatementAst]},$true)) {
    if ($node.Left -is [Management.Automation.Language.VariableExpressionAst] -and $readonlyNames -contains $node.Left.VariablePath.UserPath) { throw 'Assignment to a PowerShell reserved variable' }
}
foreach ($name in @('SafeRelativeName','ValidateFiles','SelectSource','NoLinks','Private','CheckPrivateRoot','CheckDesktopIdentity')) {
    $fn=$ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name},$false)
    if (!$fn) { throw 'Missing policy function' }
    . ([scriptblock]::Create($fn.Extent.Text))
}
$count=0
function Reject([scriptblock]$action) {
    $failed=$false
    try { & $action | Out-Null } catch { $failed=$true }
    if (!$failed) { throw 'Expected rejection' }
    $script:count++
}
foreach ($name in @('../escape','a/../escape','C:/escape','/escape','a\escape','a:stream','a//b','a./b','assets/NUL.txt','FeilingClient.exe ')) {
    Reject { SafeRelativeName $name }
}
SafeRelativeName 'assets/favicon.ico'; $count++
$files=@(@{name='FeilingClient.exe';hash=('a'*64)},@{name='updater.exe';hash=('b'*64)})
ValidateFiles $files; $count++
Reject { ValidateFiles @($files[0],$files[0]) }
Reject { ValidateFiles @($files[0]) }
$sources=@(@{productCode='{A}';msiHash=('c'*64);files=$files},@{productCode='{B}';msiHash=('d'*64);files=$files})
if ((SelectSource $sources '{A}' ('c'*64)).productCode -ne '{A}') { throw 'Wrong source selection' }; $count++
if ((SelectSource $sources '{B}' ('d'*64)).productCode -ne '{B}') { throw 'Wrong source selection' }; $count++
Reject { SelectSource $sources '{UNKNOWN}' ('c'*64) }
Reject { SelectSource $sources '{A}' ('d'*64) }
Reject { SelectSource @($sources[0],$sources[0]) '{A}' ('c'*64) }
$OriginSid=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
CheckDesktopIdentity; $count++
$OriginSid='S-1-5-21-1-2-3-9999'
Reject { CheckDesktopIdentity }
$root=Join-Path $env:TEMP ('FeilingPolicy-'+[Guid]::NewGuid().ToString('N'))
try { Private $root; CheckPrivateRoot; $count++ }
finally { if (Test-Path $root) { Remove-Item $root -Force } }
@{passed=$count;failed=0;scope='Actual controller AST policy functions only; no install or service mutations'} | ConvertTo-Json
