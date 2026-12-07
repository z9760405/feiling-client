param([string]$RecoveryScript=(Join-Path $PSScriptRoot 'recover.ps1'))
$ErrorActionPreference='Stop'
Set-StrictMode -Version 2
# Load only production function ASTs. Never execute the SYSTEM recovery entrypoint.
$tokens=$null;$errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile($RecoveryScript,[ref]$tokens,[ref]$errors)
if($errors.Count){throw 'Recovery script parse error'}
foreach($node in $ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst]},$false)){
 . ([ScriptBlock]::Create($node.Extent.Text))
}
$expectedServicePath='"C:\Program Files\FeilingClient\FeilingClient.exe" --service'
$active='C:\synthetic\active.json';$transactionRoot='C:\synthetic';$id='test';$taskName='test'
$marker='C:\synthetic\marker';$registry='HKLM:\synthetic'
function Get-CimInstance { param($ClassName,$Filter) return $script:svc }
function Invoke-CimMethod {
 param($InputObject,$MethodName)
 if($MethodName -ne 'Delete'){throw 'Unexpected method'}
 $script:deletes++
 if($script:deleteMode -eq 'denied'){return [pscustomobject]@{ReturnValue=2}}
 if($script:deleteMode -ne 'pending'){$script:svc=$null}
 return [pscustomobject]@{ReturnValue=0}
}
function Registered { param($product) return $product -and $script:registered.Contains($product) }
function Test-Path { param($Path,$LiteralPath) return $Path -eq $marker -and $script:markerPresent }
function Get-ItemProperty { param($Path,$Name,$ErrorAction) return $script:profileRegistration }
function Atomic-Json { param($path,$value) $script:finished=$value.status }
function Start-Process { param($FilePath,$ArgumentList,$WindowStyle) $script:taskDeletes++ }
function Reset {
 $script:state=[pscustomobject]@{hadService=$false;oldRunning=$false;oldProduct=$null;newProduct='new';hadMarker=$false;oldRegistry=$null}
 $script:svc=[pscustomobject]@{Name='FeilingClientService';PathName=$expectedServicePath;StartName='LocalSystem';State='Stopped';ProcessId=0}
 $script:deletes=0;$script:deleteMode='ok';$script:finished=$null;$script:registered=@()
 $script:markerPresent=$false;$script:profileRegistration=$null
}
function Reject([scriptblock]$action){$rejected=$false;try{& $action}catch{$rejected=$true};if(!$rejected){throw 'Expected rejection'}}
$tests=[ordered]@{
 'recovered refuses orphan even with absent product'={Finish 'recovered';throw 'Orphan was incorrectly accepted'}
 'absent registration orphan removed'={Remove-OrphanService -TimeoutSeconds 0;if($script:svc -or $script:deletes -ne 1){throw 'Orphan not removed'};Finish 'recovered';if($script:finished -ne 'recovered'){throw 'Not finalized'}}
 'previous service is never deleted'={$script:state.hadService=$true;Remove-OrphanService -TimeoutSeconds 0;if($script:deletes){throw 'Deleted old service'};Finish 'recovered'}
 'foreign service path rejected'={$script:svc.PathName='C:\Other.exe';Reject {Remove-OrphanService -TimeoutSeconds 0};if($script:deletes){throw 'Deleted foreign service'}}
 'foreign service account rejected'={$script:svc.StartName='OtherUser';Reject {Remove-OrphanService -TimeoutSeconds 0};if($script:deletes){throw 'Deleted foreign account'}}
 'running service is not deleted'={$script:svc.State='Running';$script:svc.ProcessId=42;Reject {Remove-OrphanService -TimeoutSeconds 0};if($script:deletes){throw 'Deleted running service'}}
 'failed deletion cannot finalize'={$script:deleteMode='denied';Reject {Remove-OrphanService -TimeoutSeconds 0};Reject {Finish 'recovered'};if($script:finished){throw 'False success'}}
 'pending deletion cannot finalize'={$script:deleteMode='pending';Reject {Remove-OrphanService -TimeoutSeconds 0};Reject {Finish 'recovered'}}
 'registered interrupted product cannot finalize'={$script:svc=$null;$script:registered=@('new');Reject {Finish 'recovered'}}
 'previous service missing cannot finalize'={$script:state.hadService=$true;$script:svc=$null;Reject {Finish 'recovered'}}
 'previous running service must run'={$script:state.hadService=$true;$script:state.oldRunning=$true;Reject {Finish 'recovered'}}
 'prior product registration required'={$script:state.oldProduct='old';$script:svc=$null;Reject {Finish 'recovered'}}
 'missing ownership snapshot rejected'={$script:state.hadService=$null;Reject {Remove-OrphanService -TimeoutSeconds 0};Reject {Finish 'recovered'};if($script:deletes){throw 'Deleted without ownership'}}
 'residual profile marker cannot finalize'={$script:svc=$null;$script:markerPresent=$true;Reject {Finish 'recovered'}}
 'residual profile registration cannot finalize'={$script:svc=$null;$script:profileRegistration=[pscustomobject]@{ProfilePath='C:\wrong'};Reject {Finish 'recovered'}}
 'registered product must be uninstalled before deletion'={$script:registered=@('new');Reject {Remove-OrphanService -TimeoutSeconds 0};if($script:deletes){throw 'Deleted before MSI removal'}}
 'committed path unchanged'={Finish 'committed';if($script:finished -ne 'committed'){throw 'Commit broken'}}
}
$failed=0
foreach($name in $tests.Keys){
 Reset
 try{
  if($name -eq 'recovered refuses orphan even with absent product'){Reject {Finish 'recovered'};if($script:finished){throw 'False success'}}
  else{& $tests[$name]}
  Write-Output ('PASS '+$name)
 }catch{$failed++;Write-Output ('FAIL '+$name+': '+$_.Exception.Message)}
}
if($failed){throw "$failed recovery regression tests failed"}
Write-Output ('PASS '+$tests.Count+' production-function recovery regressions; no real services touched')
