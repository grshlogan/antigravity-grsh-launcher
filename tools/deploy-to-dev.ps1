#Requires -Version 5.1
<#
.SYNOPSIS
    Builds the release control panel using an external CARGO_TARGET_DIR and
    atomically deploys Antigravity-Control.exe, script/, and templates/ to TargetRoot
    without modifying TargetRoot config.toml, runtime/, data/, logs/, or .local/.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$TargetRoot,

    [string]$TargetDir = '',

    [switch]$NoBundledFonts
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Utf8NoBom = [System.Text.UTF8Encoding]::new($false)

function Write-Diag {
    param([string]$Message)
    [Console]::Error.WriteLine($Message)
}

function Fail-Script {
    param(
        [int]$ExitCode,
        [string]$Code,
        [string]$Message
    )
    Write-Diag ("[{0}] {1}" -f $Code, $Message)
    $errObj = [ordered]@{
        ok    = $false
        error = [ordered]@{
            code    = $Code
            message = $Message
        }
    }
    [Console]::Out.WriteLine(($errObj | ConvertTo-Json -Depth 6 -Compress))
    exit $ExitCode
}

function Get-FileHashHex {
    param([string]$FilePath)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $FilePath).Hash.ToLowerInvariant()
}

function Test-ReparsePoint {
    param([string]$PathToCheck)
    if (-not (Test-Path -LiteralPath $PathToCheck)) {
        return $false
    }
    $item = Get-Item -LiteralPath $PathToCheck -Force
    return (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)
}

function Test-UnsafeRoot {
    param([string]$Candidate)
    if ($Candidate.StartsWith('\\')) {
        return $true
    }
    $full = [System.IO.Path]::GetFullPath($Candidate).TrimEnd('\', '/')
    if ($full.StartsWith('\\')) {
        return $true
    }
    $driveRoot = [System.IO.Path]::GetPathRoot($full).TrimEnd('\', '/')
    if ($full.Equals($driveRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
        return $true
    }
    $systemSubtreeBlocked = @(
        $env:SystemRoot,
        $env:ProgramFiles,
        ${env:ProgramFiles(x86)}
    )
    foreach ($b in $systemSubtreeBlocked) {
        if (-not [string]::IsNullOrWhiteSpace($b)) {
            $bNorm = [System.IO.Path]::GetFullPath($b).TrimEnd('\', '/')
            if ($full.Equals($bNorm, [System.StringComparison]::OrdinalIgnoreCase) -or
                $full.StartsWith($bNorm + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
                return $true
            }
        }
    }
    $usersParent = if (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) {
        Split-Path -Parent $env:USERPROFILE
    } else {
        ''
    }
    foreach ($b in @($usersParent, $env:USERPROFILE, $env:APPDATA, $env:LOCALAPPDATA)) {
        if (-not [string]::IsNullOrWhiteSpace($b)) {
            $bNorm = [System.IO.Path]::GetFullPath($b).TrimEnd('\', '/')
            if ($full.Equals($bNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
                return $true
            }
        }
    }
    return $false
}

function Assert-NoReparseChain {
    param(
        [string]$BaseRoot,
        [string]$TargetPath
    )
    $baseNorm = [System.IO.Path]::GetFullPath($BaseRoot).TrimEnd('\', '/')
    $curr = [System.IO.Path]::GetFullPath($TargetPath)
    while ($true) {
        if (Test-ReparsePoint -PathToCheck $curr) {
            Fail-Script -ExitCode 3 -Code 'REPARSE_POINT_DETECTED' -Message ("Refusing to traverse reparse point: {0}" -f $curr)
        }
        if ($curr.TrimEnd('\', '/').Equals($baseNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
            break
        }
        $parent = [System.IO.Path]::GetDirectoryName($curr)
        if ([string]::IsNullOrEmpty($parent) -or $parent -eq $curr) {
            break
        }
        $curr = $parent
    }
}

function Copy-FileAtomicVerified {
    param(
        [string]$SourcePath,
        [string]$DestinationPath,
        [string]$BaseRoot = ''
    )
    $parent = [System.IO.Path]::GetDirectoryName($DestinationPath)
    if (-not [string]::IsNullOrWhiteSpace($BaseRoot)) {
        Assert-NoReparseChain -BaseRoot $BaseRoot -TargetPath $parent
    }
    elseif (Test-ReparsePoint -PathToCheck $parent) {
        Fail-Script -ExitCode 3 -Code 'REPARSE_POINT_DETECTED' -Message ("Target directory is a reparse point: {0}" -f $parent)
    }
    if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    if (-not [string]::IsNullOrWhiteSpace($BaseRoot)) {
        Assert-NoReparseChain -BaseRoot $BaseRoot -TargetPath $parent
    }
    elseif (Test-ReparsePoint -PathToCheck $parent) {
        Fail-Script -ExitCode 3 -Code 'REPARSE_POINT_DETECTED' -Message ("Target directory is a reparse point: {0}" -f $parent)
    }
    $expectedSha = Get-FileHashHex -FilePath $SourcePath
    $tempPath = Join-Path -Path $parent -ChildPath ('.deploy-tmp-' + [guid]::NewGuid().ToString('N'))
    try {
        Copy-Item -LiteralPath $SourcePath -Destination $tempPath -Force
        $stagedSha = Get-FileHashHex -FilePath $tempPath
        if ($stagedSha -ne $expectedSha) {
            Fail-Script -ExitCode 5 -Code 'HASH_MISMATCH' -Message ("Staged copy SHA-256 mismatch for {0}" -f $DestinationPath)
        }
        if (Test-Path -LiteralPath $DestinationPath) {
            if (Test-ReparsePoint -PathToCheck $DestinationPath) {
                Fail-Script -ExitCode 3 -Code 'REPARSE_POINT_DETECTED' -Message ("Target file is a reparse point: {0}" -f $DestinationPath)
            }
            [System.IO.File]::Replace($tempPath, $DestinationPath, [NullString]::Value)
        }
        else {
            Move-Item -LiteralPath $tempPath -Destination $DestinationPath
        }
    }
    finally {
        if (Test-Path -LiteralPath $tempPath) {
            Remove-Item -LiteralPath $tempPath -Force -ErrorAction SilentlyContinue
        }
    }
    return $expectedSha
}

# Additive-only sync: copies current files into script/ and templates/ without deleting unknown target files.
function Deploy-DirectoryTree {
    param(
        [string]$SourceDir,
        [string]$DestDir,
        [string]$RelPrefix,
        [string]$BaseRoot,
        [System.Collections.Generic.List[object]]$ManifestList
    )
    if (-not (Test-Path -LiteralPath $SourceDir -PathType Container)) {
        Fail-Script -ExitCode 1 -Code 'SOURCE_MISSING' -Message ("Missing source directory: {0}" -f $SourceDir)
    }
    $files = @(Get-ChildItem -LiteralPath $SourceDir -File -Recurse -Force)
    $srcNorm = [System.IO.Path]::GetFullPath($SourceDir).TrimEnd('\', '/')
    $excludedDirNames = @('node_modules', '.git', '__pycache__')
    foreach ($f in $files) {
        if (Test-ReparsePoint -PathToCheck $f.FullName) {
            Fail-Script -ExitCode 3 -Code 'REPARSE_POINT_DETECTED' -Message ("Source file is a reparse point: {0}" -f $f.FullName)
        }
        $rel = $f.FullName.Substring($srcNorm.Length).TrimStart('\', '/')
        $segments = $rel -split '[\\/]'
        if (@($segments | Where-Object { $excludedDirNames -contains $_ }).Count -gt 0) {
            continue
        }
        $leaf = $f.Name
        if ($leaf -ieq '.env' -or $leaf -ilike '.env.*' -or
            $leaf -ilike '*.tmp' -or $leaf -ilike '*.bak' -or $leaf -ilike '*.log' -or
            $leaf -ilike '.deploy-tmp-*' -or $leaf -ieq '.DS_Store' -or $leaf -ieq 'Thumbs.db') {
            continue
        }
        $dstFile = Join-Path -Path $DestDir -ChildPath $rel
        $sha = Copy-FileAtomicVerified -SourcePath $f.FullName -DestinationPath $dstFile -BaseRoot $BaseRoot
        $ManifestList.Add([ordered]@{
            path   = ($RelPrefix + '/' + $rel.Replace('\', '/'))
            sha256 = $sha
            bytes  = [int64]$f.Length
        })
    }
}

$RepoRoot = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path.TrimEnd('\', '/')
if (-not (Test-Path -LiteralPath $TargetRoot -PathType Container)) {
    Fail-Script -ExitCode 1 -Code 'TARGET_ROOT_NOT_FOUND' -Message ("TargetRoot does not exist: {0}" -f $TargetRoot)
}
$ResolvedTargetRoot = (Resolve-Path -LiteralPath $TargetRoot).Path.TrimEnd('\', '/')
if (Test-UnsafeRoot -Candidate $ResolvedTargetRoot) {
    Fail-Script -ExitCode 1 -Code 'ROOT_UNSAFE' -Message ("Refusing to deploy into system, UNC, or drive root: {0}" -f $ResolvedTargetRoot)
}

$EffectiveCargoTarget = if (-not [string]::IsNullOrWhiteSpace($TargetDir)) { $TargetDir } else { $env:CARGO_TARGET_DIR }
if ([string]::IsNullOrWhiteSpace($EffectiveCargoTarget)) {
    Fail-Script -ExitCode 1 -Code 'TARGET_DIR_REQUIRED' -Message 'An external CARGO_TARGET_DIR is required (pass -TargetDir or set CARGO_TARGET_DIR).'
}
$EffectiveCargoTarget = [System.IO.Path]::GetFullPath($EffectiveCargoTarget).TrimEnd('\', '/')

$TargetExe = Join-Path -Path $ResolvedTargetRoot -ChildPath 'Antigravity-Control.exe'
$runningPanel = @(Get-CimInstance -ClassName Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.Equals($TargetExe, [System.StringComparison]::OrdinalIgnoreCase)
})
if ($runningPanel.Count -gt 0) {
    Fail-Script -ExitCode 2 -Code 'PANEL_RUNNING' -Message 'Target Antigravity-Control.exe is currently running; close it before deploying.'
}

$GuiManifest = Join-Path -Path $RepoRoot -ChildPath 'gui\Cargo.toml'
if (-not (Test-Path -LiteralPath $GuiManifest -PathType Leaf)) {
    Fail-Script -ExitCode 1 -Code 'MANIFEST_MISSING' -Message ("Missing GUI manifest: {0}" -f $GuiManifest)
}

$cargoArgs = @('build', '--manifest-path', $GuiManifest, '--release', '--locked')
if ($NoBundledFonts) {
    $cargoArgs += '--no-default-features'
}

Write-Diag ("Building release panel into {0}..." -f $EffectiveCargoTarget)
$prevCargoTarget = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_TARGET_DIR = $EffectiveCargoTarget
    & cargo @cargoArgs | Out-Null
    $buildExit = $LASTEXITCODE
}
finally {
    $env:CARGO_TARGET_DIR = $prevCargoTarget
}
if ($buildExit -ne 0) {
    Fail-Script -ExitCode $buildExit -Code 'BUILD_FAILED' -Message ("cargo build failed with exit code {0}." -f $buildExit)
}

$releaseDir = Join-Path -Path $EffectiveCargoTarget -ChildPath 'release'
$candidates = @(foreach ($candidateName in @('antigravity-panel.exe', 'Antigravity-Control.exe')) {
    $candidatePath = Join-Path -Path $releaseDir -ChildPath $candidateName
    if (Test-Path -LiteralPath $candidatePath -PathType Leaf) {
        Get-Item -LiteralPath $candidatePath -Force
    }
})
if ($candidates.Count -eq 0) {
    Fail-Script -ExitCode 1 -Code 'ARTIFACT_MISSING' -Message ("Built release executable not found under {0}." -f $releaseDir)
}
$builtExe = ($candidates | Sort-Object -Property LastWriteTimeUtc -Descending | Select-Object -First 1).FullName

$timestamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
$backupDir = Join-Path -Path $ResolvedTargetRoot -ChildPath ("backups\deploy-{0}" -f $timestamp)
$priorExeSha = $null
$builtAgCli = Join-Path -Path $releaseDir -ChildPath 'ag-cli.exe'
$TargetAgCli = Join-Path -Path $ResolvedTargetRoot -ChildPath 'ag-cli.exe'
$hasBuiltAgCli = Test-Path -LiteralPath $builtAgCli -PathType Leaf
$priorAgCliSha = $null
if ($hasBuiltAgCli) {
    $runningCli = @(Get-CimInstance -ClassName Win32_Process | Where-Object {
        $_.ExecutablePath -and $_.ExecutablePath.Equals($TargetAgCli, [System.StringComparison]::OrdinalIgnoreCase)
    })
    if ($runningCli.Count -gt 0) {
        Fail-Script -ExitCode 2 -Code 'CLI_SHIM_RUNNING' -Message 'Target ag-cli.exe is currently running; close it before deploying.'
    }
}
if ((Test-Path -LiteralPath $TargetExe -PathType Leaf) -or ($hasBuiltAgCli -and (Test-Path -LiteralPath $TargetAgCli -PathType Leaf))) {
    Assert-NoReparseChain -BaseRoot $ResolvedTargetRoot -TargetPath $backupDir
    New-Item -ItemType Directory -Path $backupDir -Force | Out-Null
    Assert-NoReparseChain -BaseRoot $ResolvedTargetRoot -TargetPath $backupDir
    $backedUpFiles = @()
    if (Test-Path -LiteralPath $TargetExe -PathType Leaf) {
        $priorExeSha = Get-FileHashHex -FilePath $TargetExe
        Copy-Item -LiteralPath $TargetExe -Destination (Join-Path -Path $backupDir -ChildPath 'Antigravity-Control.exe') -Force
        $backedUpFiles += [ordered]@{ file = 'Antigravity-Control.exe'; sha256 = $priorExeSha }
    }
    if ($hasBuiltAgCli -and (Test-Path -LiteralPath $TargetAgCli -PathType Leaf)) {
        $priorAgCliSha = Get-FileHashHex -FilePath $TargetAgCli
        Copy-Item -LiteralPath $TargetAgCli -Destination (Join-Path -Path $backupDir -ChildPath 'ag-cli.exe') -Force
        $backedUpFiles += [ordered]@{ file = 'ag-cli.exe'; sha256 = $priorAgCliSha }
    }
    $backupManifest = [ordered]@{
        schema_version = 1
        backed_up_utc  = $timestamp
        files          = $backedUpFiles
    }
    [System.IO.File]::WriteAllText((Join-Path -Path $backupDir -ChildPath 'manifest.sha256.json'), ($backupManifest | ConvertTo-Json -Depth 4), $Utf8NoBom)
}

$deployedFiles = New-Object System.Collections.Generic.List[object]
$exeSwapped = $false
$agCliSwapped = $false
$newAgCliSha = $null
try {
    Deploy-DirectoryTree -SourceDir (Join-Path -Path $RepoRoot -ChildPath 'script') -DestDir (Join-Path -Path $ResolvedTargetRoot -ChildPath 'script') -RelPrefix 'script' -BaseRoot $ResolvedTargetRoot -ManifestList $deployedFiles
    Deploy-DirectoryTree -SourceDir (Join-Path -Path $RepoRoot -ChildPath 'templates') -DestDir (Join-Path -Path $ResolvedTargetRoot -ChildPath 'templates') -RelPrefix 'templates' -BaseRoot $ResolvedTargetRoot -ManifestList $deployedFiles

    $newExeSha = Copy-FileAtomicVerified -SourcePath $builtExe -DestinationPath $TargetExe -BaseRoot $ResolvedTargetRoot
    $exeSwapped = $true
    $deployedFiles.Add([ordered]@{
        path   = 'Antigravity-Control.exe'
        sha256 = $newExeSha
        bytes  = [int64](Get-Item -LiteralPath $TargetExe).Length
    })
    if ($hasBuiltAgCli) {
        $newAgCliSha = Copy-FileAtomicVerified -SourcePath $builtAgCli -DestinationPath $TargetAgCli -BaseRoot $ResolvedTargetRoot
        $agCliSwapped = $true
        $deployedFiles.Add([ordered]@{
            path   = 'ag-cli.exe'
            sha256 = $newAgCliSha
            bytes  = [int64](Get-Item -LiteralPath $TargetAgCli).Length
        })
    }
}
catch {
    $deployErr = $_.Exception.Message
    if ($exeSwapped -and $null -ne $priorExeSha) {
        $backupExe = Join-Path -Path $backupDir -ChildPath 'Antigravity-Control.exe'
        if (Test-Path -LiteralPath $backupExe -PathType Leaf) {
            try {
                Copy-FileAtomicVerified -SourcePath $backupExe -DestinationPath $TargetExe -BaseRoot $ResolvedTargetRoot | Out-Null
            }
            catch {
                Write-Diag ("Rollback warning restoring prior executable: {0}" -f $_.Exception.Message)
            }
        }
    }
    if ($agCliSwapped -and $null -ne $priorAgCliSha) {
        $backupCli = Join-Path -Path $backupDir -ChildPath 'ag-cli.exe'
        if (Test-Path -LiteralPath $backupCli -PathType Leaf) {
            try {
                Copy-FileAtomicVerified -SourcePath $backupCli -DestinationPath $TargetAgCli -BaseRoot $ResolvedTargetRoot | Out-Null
            }
            catch {
                Write-Diag ("Rollback warning restoring prior ag-cli.exe: {0}" -f $_.Exception.Message)
            }
        }
    }
    Fail-Script -ExitCode 6 -Code 'DEPLOY_FAILED' -Message ("Deployment failed: {0}" -f $deployErr)
}

$result = [ordered]@{
    ok               = $true
    target_root      = $ResolvedTargetRoot
    cargo_target_dir = $EffectiveCargoTarget
    no_bundled_fonts = [bool]$NoBundledFonts
    exe_sha256       = $newExeSha
    prior_exe_sha256 = $priorExeSha
    ag_cli_sha256    = $newAgCliSha
    prior_ag_cli_sha256 = $priorAgCliSha
    backup_dir       = if ($null -ne $priorExeSha -or $null -ne $priorAgCliSha) { $backupDir } else { $null }
    deployed_count   = $deployedFiles.Count
}
[Console]::Out.WriteLine(($result | ConvertTo-Json -Depth 6))
exit 0
