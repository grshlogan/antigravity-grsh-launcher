[CmdletBinding(SupportsShouldProcess=$true)]
param([switch]$Remove, [switch]$Apply)
. (Join-Path $PSScriptRoot 'common.ps1')
$prefix = 'AGYISO'
$programs = @()
foreach ($dir in @((Join-Path $Script:AgRoot 'app'), (Join-Path $Script:AgRoot 'firefox\app'))) {
  if (Test-Path -LiteralPath $dir) {
    $programs += Get-ChildItem -LiteralPath $dir -Filter '*.exe' -File | Select-Object -ExpandProperty FullName
  }
}
$programs = @($programs | Sort-Object -Unique)
if ($Remove) {
  if ($PSCmdlet.ShouldProcess("$prefix-*", 'remove firewall rules')) {
    Get-NetFirewallRule -DisplayName "$prefix-*" -ErrorAction SilentlyContinue | Remove-NetFirewallRule
  }
  'firewall_removed=True'
  exit 0
}
if (-not $Apply) {
  "would_cover_programs=$($programs.Count)"
  'firewall_apply_required=-Apply'
  exit 0
}
foreach ($program in $programs) {
  $leaf = [IO.Path]::GetFileName($program)
  $v4 = "$prefix-Block-$leaf-IPv4"
  $v6 = "$prefix-Block-$leaf-IPv6"
  if ($PSCmdlet.ShouldProcess($program, 'create AGYISO direct-egress block rules')) {
    if (-not (Get-NetFirewallRule -DisplayName $v4 -ErrorAction SilentlyContinue)) {
      New-NetFirewallRule -DisplayName $v4 -Direction Outbound -Action Block -Program $program -Protocol Any -RemoteAddress @('0.0.0.0-126.255.255.255','128.0.0.0-255.255.255.255') -Profile Any -Description 'AGYISO: block direct IPv4 application egress; 127.0.0.0/8 remains local proxy only.' | Out-Null
    }
    if (-not (Get-NetFirewallRule -DisplayName $v6 -ErrorAction SilentlyContinue)) {
      New-NetFirewallRule -DisplayName $v6 -Direction Outbound -Action Block -Program $program -Protocol Any -RemoteAddress '::/0' -Profile Any -Description 'AGYISO: block IPv6 application egress.' | Out-Null
    }
  }
}
"firewall_rules_created_for=$($programs.Count)"
