[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$FixtureRoot,[ValidateSet('Capture','Observe','MockOrdinary','Cleanup')][string]$Mode='Observe',[int]$ClientPort,[int]$ServerPort,[string]$RecordsFile)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=New-Object Text.UTF8Encoding($false)
$full=[IO.Path]::GetFullPath($FixtureRoot);$scratch=[IO.Path]::GetFullPath($env:PI_SCRATCH_DIR).TrimEnd('\')+'\'
if(-not $full.StartsWith($scratch,[StringComparison]::OrdinalIgnoreCase) -or -not (Test-Path -LiteralPath (Join-Path $full '.test-owned'))){throw 'Only explicitly marked scratch fixtures are accepted.'}
. (Join-Path $full 'script\panel-core.ps1')
$processes=@(Get-AgFirefoxProcesses)
$fixtureProfiles=@(Get-AgRegisteredProfilePaths|Where-Object {$_ -and $_.StartsWith($full+'\',[StringComparison]::OrdinalIgnoreCase)})
function Get-FixtureProfileProof([object]$Process) {
  $current=$Process
  for($depth=0;$current -and $depth -lt 32;$depth++) {
    foreach($profile in $fixtureProfiles) {
      if(Test-AgFirefoxProfileArgument $current $profile) { return [pscustomobject]@{path=$profile;pid=[int]$current.ProcessId;creation_ticks=[string]$current.CreationDate.ToUniversalTime().Ticks} }
    }
    $parents=@($processes|Where-Object {$_.ProcessId -eq $current.ParentProcessId})
    if(-not $parents.Count){break};$current=$parents[0]
  }
  return $null
}
$records=@($processes|ForEach-Object {$proof=Get-FixtureProfileProof $_;[ordered]@{pid=[int]$_.ProcessId;exe=$_.ExecutablePath;creation_ticks=[string]$_.CreationDate.ToUniversalTime().Ticks;profile_path=$(if($proof){$proof.path}else{''});profile_pid=$(if($proof){$proof.pid}else{0});profile_creation_ticks=$(if($proof){$proof.creation_ticks}else{''})}})
if($Mode -eq 'Capture'){
  $candidates=@($processes|Where-Object {(Test-AgFirefoxProfileArgument $_ $Script:FirefoxProfile) -and [string]$_.CommandLine -notmatch '(?:^|\s)-contentproc(?:\s|$)'})
  $sockets=@(Get-NetTCPConnection -LocalPort $ClientPort -RemotePort $ServerPort -ErrorAction SilentlyContinue|Where-Object {$_.LocalAddress -in @('127.0.0.1','::1')})
  $selected=$null
  foreach($socket in $sockets){
    $cursor=[int]$socket.OwningProcess
    for($i=0;$i -lt 32;$i++){
      $match=@($candidates|Where-Object {$_.ProcessId -eq $cursor});if($match.Count){$selected=$match[0];break}
      $parent=@($processes|Where-Object {$_.ProcessId -eq $cursor});if(-not $parent.Count){break};$cursor=[int]$parent[0].ParentProcessId
    }
    if($selected){break}
  }
  if(-not $selected){throw 'No profile-owning Firefox ancestor of the real loopback socket was found.'}
  Save-AgRuntimeSettings
  Save-AgFirefoxIdentity $selected
  [ordered]@{pid=[int]$selected.ProcessId;profile=$Script:FirefoxProfile;verified=[bool](Get-AgRecordedFirefox);direct_callback_owned=$true;records=$records}|ConvertTo-Json -Depth 10 -Compress
}elseif($Mode -eq 'MockOrdinary'){
  $identity=Read-AgJson $Script:FirefoxIdentity
  $mock=[pscustomobject]@{ProcessId=[int]$identity.pid;ExecutablePath='C:\Program Files\Mozilla Firefox\firefox.exe';CreationDate=[DateTime]::UtcNow;CommandLine='firefox.exe -profile "ordinary-profile"'}
  $found=& {function Get-CimInstance {param($ClassName,$Filter) return $mock};Get-AgRecordedFirefox}
  [ordered]@{ordinary_executable_rejected=(-not [bool]$found);kind='mock'}|ConvertTo-Json -Compress
}elseif($Mode -eq 'Cleanup'){
  $path=[IO.Path]::GetFullPath($RecordsFile)
  if(-not $path.StartsWith((Join-Path $full '.local')+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Cleanup records must be within this fixture.'}
  $saved=Get-Content -LiteralPath $path -Raw -Encoding UTF8|ConvertFrom-Json
  # Children first, while their independently verified profile-owning parent is still alive.
  foreach($record in @($saved|Sort-Object -Property @{Expression={if($_.pid -eq $_.profile_pid){1}else{0}}})){
    $item=Get-CimInstance Win32_Process -Filter "ProcessId = $([int]$record.pid)" -ErrorAction SilentlyContinue
    $parent=Get-CimInstance Win32_Process -Filter "ProcessId = $([int]$record.profile_pid)" -ErrorAction SilentlyContinue
    $proof=Get-FixtureProfileProof $item
    if($item -and $parent -and $proof -and $item.ExecutablePath -ieq $Script:FirefoxExe -and $record.exe -ieq $Script:FirefoxExe -and [string]$item.CreationDate.ToUniversalTime().Ticks -eq [string]$record.creation_ticks -and $parent.ExecutablePath -ieq $Script:FirefoxExe -and [string]$parent.CreationDate.ToUniversalTime().Ticks -eq [string]$record.profile_creation_ticks -and $proof.pid -eq [int]$record.profile_pid -and $proof.path -ieq [string]$record.profile_path -and (Test-AgFirefoxProfileArgument $parent ([string]$record.profile_path))){Stop-Process -Id $item.ProcessId -ErrorAction SilentlyContinue}
  }
  [ordered]@{cleaned=$true}|ConvertTo-Json -Compress
}else{[ordered]@{records=$records}|ConvertTo-Json -Depth 10 -Compress}
