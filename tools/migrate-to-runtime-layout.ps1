#Requires -Version 5.1
<#
.SYNOPSIS
    Migrates a legacy antigravity-grsh-launcher installation to the unified
    runtime/ + data/ + logs/ layout with SHA-256 verification and atomic config.toml updates.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Root,

    [switch]$DryRun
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
        ok      = $false
        dry_run = [bool]$DryRun
        error   = [ordered]@{
            code    = $Code
            message = $Message
        }
    }
    [Console]::Out.WriteLine(($errObj | ConvertTo-Json -Depth 6 -Compress))
    exit $ExitCode
}

function Test-ReparsePoint {
    param([string]$PathToCheck)
    if (-not (Test-Path -LiteralPath $PathToCheck)) {
        return $false
    }
    $item = Get-Item -LiteralPath $PathToCheck -Force
    return (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)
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
    $exactBlocked = @(
        $usersParent,
        $env:USERPROFILE,
        $env:APPDATA,
        $env:LOCALAPPDATA
    )
    foreach ($b in $exactBlocked) {
        if (-not [string]::IsNullOrWhiteSpace($b)) {
            $bNorm = [System.IO.Path]::GetFullPath($b).TrimEnd('\', '/')
            if ($full.Equals($bNorm, [System.StringComparison]::OrdinalIgnoreCase)) {
                return $true
            }
        }
    }
    return $false
}

function Get-FileHashHex {
    param([string]$FilePath)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $FilePath).Hash.ToLowerInvariant()
}

function Collect-FileMoves {
    param(
        [string]$BaseRoot,
        [string]$SourceRel,
        [string]$TargetRel,
        [string[]]$ExcludeNames = @()
    )
    $srcPath = Join-Path -Path $BaseRoot -ChildPath $SourceRel
    $dstPath = Join-Path -Path $BaseRoot -ChildPath $TargetRel
    $results = New-Object System.Collections.Generic.List[object]
    if (-not (Test-Path -LiteralPath $srcPath)) {
        return $results
    }
    Assert-NoReparseChain -BaseRoot $BaseRoot -TargetPath $srcPath
    Assert-NoReparseChain -BaseRoot $BaseRoot -TargetPath $dstPath
    $srcItem = Get-Item -LiteralPath $srcPath -Force
    if ($srcItem.PSIsContainer) {
        $children = Get-ChildItem -LiteralPath $srcPath -Force
        foreach ($child in $children) {
            if ($ExcludeNames -contains $child.Name) {
                continue
            }
            $childSrcRel = Join-Path -Path $SourceRel -ChildPath $child.Name
            $childDstRel = Join-Path -Path $TargetRel -ChildPath $child.Name
            $subMoves = Collect-FileMoves -BaseRoot $BaseRoot -SourceRel $childSrcRel -TargetRel $childDstRel
            foreach ($m in $subMoves) {
                $results.Add($m)
            }
        }
    }
    else {
        $sha = Get-FileHashHex -FilePath $srcPath
        $status = 'move'
        if (Test-Path -LiteralPath $dstPath) {
            if (Test-ReparsePoint -PathToCheck $dstPath) {
                Fail-Script -ExitCode 3 -Code 'REPARSE_POINT_DETECTED' -Message ("Target is a reparse point: {0}" -f $dstPath)
            }
            $dstItem = Get-Item -LiteralPath $dstPath -Force
            if ($dstItem.PSIsContainer) {
                Fail-Script -ExitCode 4 -Code 'TARGET_CONFLICT' -Message ("Target path is already a directory: {0}" -f $TargetRel)
            }
            $dstSha = Get-FileHashHex -FilePath $dstPath
            if ($dstSha -ne $sha) {
                Fail-Script -ExitCode 4 -Code 'TARGET_CONFLICT' -Message ("Target file exists with different SHA-256: {0}" -f $TargetRel)
            }
            $status = 'skip_identical'
        }
        $results.Add([ordered]@{
            source_rel = $SourceRel.Replace('\', '/')
            target_rel = $TargetRel.Replace('\', '/')
            sha256     = $sha
            bytes      = [int64]$srcItem.Length
            action     = $status
        })
    }
    return $results
}

function Update-ConfigTomlContent {
    param([string]$OriginalText)

    $hadBom = $OriginalText.StartsWith([char]0xFEFF)
    $clean = if ($hadBom) { $OriginalText.Substring(1) } else { $OriginalText }
    $newline = if ($clean.Contains("`r`n")) { "`r`n" } else { "`n" }
    $lines = New-Object System.Collections.Generic.List[string]
    foreach ($line in ($clean -split "`r?`n")) {
        $lines.Add($line)
    }

    $exactMap = @{
        'paths.mihomo'             = @{ 'bin/mihomo.exe' = 'runtime/bin/mihomo.exe' }
        'paths.firefox'            = @{ 'firefox/app/firefox.exe' = 'runtime/firefox/firefox.exe' }
        'paths.app'                = @{ 'app/Antigravity.exe' = 'runtime/app/Antigravity.exe' }
        'paths.cli'                = @{ 'cli/agy.exe' = 'runtime/cli/agy.exe' }
        'paths.node'               = @{ 'bin/node.exe' = 'runtime/bin/node.exe' }
        'paths.runtime'            = @{ 'proxy/runtime' = 'data/state/proxy' }
        'paths.state'              = @{ 'proxy/runtime/state' = 'data/state' }
        'proxy.profiles_dir'       = @{ 'proxy' = 'data/proxy' }
        'firefox.new_profiles_dir' = @{ 'firefox/profiles' = 'data/firefox-profiles' }
        'usage.data_dir'           = @{ 'proxy/runtime/state/usage' = 'data/usage' }
    }

    $section = ''
    $pathsSectionIdx = -1
    $pathsInsertIdx = -1
    $hasCliKey = $false
    $changes = New-Object System.Collections.Generic.List[string]

    for ($i = 0; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[\[([^\]]+)\]\]$') {
            $section = $Matches[1].Trim()
            continue
        }
        if ($trimmed -match '^\[([^\]]+)\]$') {
            $section = $Matches[1].Trim()
            if ($section -eq 'paths') {
                $pathsSectionIdx = $i
                $pathsInsertIdx = $i + 1
            }
            continue
        }
        if ($trimmed -eq '' -or $trimmed.StartsWith('#')) {
            continue
        }
        if ($line -match '^(\s*([A-Za-z0-9_]+)\s*=\s*)("([^"]*)"|''([^'']*)'')(.*)$') {
            $prefix = $Matches[1]
            $key = $Matches[2]
            $quoteChar = if ($Matches[3].StartsWith('"')) { '"' } else { "'" }
            $valRaw = if ($quoteChar -eq '"') { $Matches[4] } else { $Matches[5] }
            $suffix = $Matches[6]
            $valNorm = $valRaw.Replace('\\', '/').Replace('\', '/')
            $fullKey = if ($section -eq '') { $key } else { "$section.$key" }

            if ($section -eq 'paths') {
                $pathsInsertIdx = $i + 1
                if ($key -eq 'cli') {
                    $hasCliKey = $true
                }
            }

            if ($exactMap.ContainsKey($fullKey) -and $exactMap[$fullKey].ContainsKey($valNorm)) {
                $newVal = $exactMap[$fullKey][$valNorm]
                $lines[$i] = ("{0}{1}{2}{1}{3}" -f $prefix, $quoteChar, $newVal, $suffix)
                $changes.Add(("{0}: {1} -> {2}" -f $fullKey, $valRaw, $newVal))
            }
            elseif ($fullKey -eq 'langpack.directory' -and $valNorm -match '^components/(.+)$') {
                $newVal = 'runtime/components/' + $Matches[1]
                $lines[$i] = ("{0}{1}{2}{1}{3}" -f $prefix, $quoteChar, $newVal, $suffix)
                $changes.Add(("{0}: {1} -> {2}" -f $fullKey, $valRaw, $newVal))
            }
            elseif ($fullKey -eq 'firefox.profiles' -and $valNorm -match '^firefox/profiles/(.+)$') {
                $newVal = 'data/firefox-profiles/' + $Matches[1]
                $lines[$i] = ("{0}{1}{2}{1}{3}" -f $prefix, $quoteChar, $newVal, $suffix)
                $changes.Add(("{0}: {1} -> {2}" -f $fullKey, $valRaw, $newVal))
            }
            elseif ($fullKey -eq 'firefox.profiles.path' -and $valNorm -match '^firefox/profiles/(.+)$') {
                $newVal = 'data/firefox-profiles/' + $Matches[1]
                $lines[$i] = ("{0}{1}{2}{1}{3}" -f $prefix, $quoteChar, $newVal, $suffix)
                $changes.Add(("{0}: {1} -> {2}" -f $fullKey, $valRaw, $newVal))
            }
            elseif (($fullKey -eq 'proxy.profiles.config' -or $fullKey -eq 'routes.config') -and $valNorm -match '^proxy/([^/]+\.ya?ml)$') {
                $newVal = 'data/proxy/' + $Matches[1]
                $lines[$i] = ("{0}{1}{2}{1}{3}" -f $prefix, $quoteChar, $newVal, $suffix)
                $changes.Add(("{0}: {1} -> {2}" -f $fullKey, $valRaw, $newVal))
            }
            elseif ($fullKey -eq 'proxy.profiles') {
                $updatedInline = $line -replace '(config\s*=\s*")proxy(?:/|\\\\)([^"/\\]+\.ya?ml)(")', '${1}data/proxy/${2}${3}'
                $updatedInline = $updatedInline -replace "(config\s*=\s*')proxy(?:/|\\)([^'/\\]+\.ya?ml)(')", '${1}data/proxy/${2}${3}'
                if ($updatedInline -ne $line) {
                    $lines[$i] = $updatedInline
                    $changes.Add('proxy.profiles: updated inline config path(s) to data/proxy/')
                }
            }
        }
        elseif ($section -eq 'proxy' -and $line -match 'config\s*=\s*["'']proxy(?:/|\\)') {
            $updatedInline = $line -replace '(config\s*=\s*")proxy(?:/|\\\\)([^"/\\]+\.ya?ml)(")', '${1}data/proxy/${2}${3}'
            $updatedInline = $updatedInline -replace "(config\s*=\s*')proxy(?:/|\\)([^'/\\]+\.ya?ml)(')", '${1}data/proxy/${2}${3}'
            if ($updatedInline -ne $line) {
                $lines[$i] = $updatedInline
                $changes.Add('proxy.profiles: updated inline config path(s) to data/proxy/')
            }
        }
        elseif ($section -eq 'firefox' -and $line -match 'path\s*=\s*["'']firefox(?:/|\\)+profiles(?:/|\\)') {
            $updatedInline = $line -replace '(path\s*=\s*")firefox(?:/|\\\\)profiles(?:/|\\\\)([^"]+)(")', '${1}data/firefox-profiles/${2}${3}'
            $updatedInline = $updatedInline -replace "(path\s*=\s*')firefox(?:/|\\)profiles(?:/|\\)([^']+)(')", '${1}data/firefox-profiles/${2}${3}'
            if ($updatedInline -ne $line) {
                $lines[$i] = $updatedInline
                $changes.Add('firefox.profiles: updated inline profile path(s) to data/firefox-profiles/')
            }
        }
    }

    if ($pathsSectionIdx -ge 0 -and -not $hasCliKey) {
        $lines.Insert($pathsInsertIdx, 'cli = "runtime/cli/agy.exe"')
        $changes.Add('paths.cli: added "runtime/cli/agy.exe"')
    }

    $output = ($lines -join $newline)
    return [ordered]@{
        text    = $output
        changes = $changes
    }
}

function Remove-EmptyDirectoryTree {
    param([string]$DirPath)
    if (-not (Test-Path -LiteralPath $DirPath)) {
        return
    }
    if (Test-ReparsePoint -PathToCheck $DirPath) {
        return
    }
    $children = @(Get-ChildItem -LiteralPath $DirPath -Force)
    foreach ($c in $children) {
        if ($c.PSIsContainer) {
            Remove-EmptyDirectoryTree -DirPath $c.FullName
        }
    }
    $remaining = @(Get-ChildItem -LiteralPath $DirPath -Force)
    if ($remaining.Count -eq 0) {
        Remove-Item -LiteralPath $DirPath -Force
    }
}

function Write-Utf8Atomic {
    param(
        [string]$DestinationPath,
        [string]$Content
    )
    $parent = [System.IO.Path]::GetDirectoryName($DestinationPath)
    if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    $tempPath = Join-Path -Path $parent -ChildPath ('.tmp-' + [guid]::NewGuid().ToString('N'))
    try {
        [System.IO.File]::WriteAllText($tempPath, $Content, $Utf8NoBom)
        if (Test-Path -LiteralPath $DestinationPath) {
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
}

if (-not (Test-Path -LiteralPath $Root -PathType Container)) {
    Fail-Script -ExitCode 1 -Code 'ROOT_NOT_FOUND' -Message ("Root directory does not exist: {0}" -f $Root)
}

$ResolvedRoot = (Resolve-Path -LiteralPath $Root).Path.TrimEnd('\', '/')
if (Test-UnsafeRoot -Candidate $ResolvedRoot) {
    Fail-Script -ExitCode 1 -Code 'ROOT_UNSAFE' -Message ("Refusing to migrate system or drive root: {0}" -f $ResolvedRoot)
}

$rootPrefix = $ResolvedRoot + '\'
$running = @(Get-CimInstance -ClassName Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.StartsWith($rootPrefix, [System.StringComparison]::OrdinalIgnoreCase)
} | ForEach-Object {
    [ordered]@{
        pid = [int]$_.ProcessId
        exe = [string]$_.ExecutablePath
    }
})
if ($running.Count -gt 0) {
    Fail-Script -ExitCode 2 -Code 'PROCESSES_RUNNING' -Message ("Detected {0} running process(es) under target root; stop them gracefully before migrating." -f $running.Count)
}

$allMoves = New-Object System.Collections.Generic.List[object]

# Ordered dependency plan:
# 1. app -> runtime/app
# 2. cli -> runtime/cli
# 3. bin -> runtime/bin
# 4. firefox/app -> runtime/firefox
# 5. firefox/profiles -> data/firefox-profiles
# 6. components -> runtime/components
foreach ($pair in @(
    @{ src = 'app'; dst = 'runtime\app' },
    @{ src = 'cli'; dst = 'runtime\cli' },
    @{ src = 'bin'; dst = 'runtime\bin' },
    @{ src = 'firefox\app'; dst = 'runtime\firefox' },
    @{ src = 'firefox\profiles'; dst = 'data\firefox-profiles' },
    @{ src = 'components'; dst = 'runtime\components' }
)) {
    $batch = Collect-FileMoves -BaseRoot $ResolvedRoot -SourceRel $pair.src -TargetRel $pair.dst
    foreach ($item in $batch) {
        $allMoves.Add($item)
    }
}

# 7. proxy/*.yaml, *.yml -> data/proxy/
$proxyDir = Join-Path -Path $ResolvedRoot -ChildPath 'proxy'
if (Test-Path -LiteralPath $proxyDir -PathType Container) {
    Assert-NoReparseChain -BaseRoot $ResolvedRoot -TargetPath $proxyDir
    $yamlFiles = @(Get-ChildItem -LiteralPath $proxyDir -File -Force | Where-Object {
        $_.Extension -ieq '.yaml' -or $_.Extension -ieq '.yml'
    })
    foreach ($yf in $yamlFiles) {
        $batch = Collect-FileMoves -BaseRoot $ResolvedRoot -SourceRel (Join-Path 'proxy' $yf.Name) -TargetRel (Join-Path 'data\proxy' $yf.Name)
        foreach ($item in $batch) {
            $allMoves.Add($item)
        }
    }
}

# 8. proxy/runtime/state/usage -> data/usage
foreach ($item in (Collect-FileMoves -BaseRoot $ResolvedRoot -SourceRel 'proxy\runtime\state\usage' -TargetRel 'data\usage')) {
    $allMoves.Add($item)
}
# 9. proxy/runtime/hotspot -> data/state/hotspot
foreach ($item in (Collect-FileMoves -BaseRoot $ResolvedRoot -SourceRel 'proxy\runtime\hotspot' -TargetRel 'data\state\hotspot')) {
    $allMoves.Add($item)
}
# 10. proxy/runtime/state/* (excluding usage) -> data/state/*
foreach ($item in (Collect-FileMoves -BaseRoot $ResolvedRoot -SourceRel 'proxy\runtime\state' -TargetRel 'data\state' -ExcludeNames @('usage'))) {
    $allMoves.Add($item)
}
# 11. proxy/runtime/* (excluding state, hotspot) -> data/state/proxy/*
foreach ($item in (Collect-FileMoves -BaseRoot $ResolvedRoot -SourceRel 'proxy\runtime' -TargetRel 'data\state\proxy' -ExcludeNames @('state', 'hotspot'))) {
    $allMoves.Add($item)
}

$configPath = Join-Path -Path $ResolvedRoot -ChildPath 'config.toml'
$configChanges = @()
$updatedConfigText = $null
$configShaBefore = $null
if (Test-Path -LiteralPath $configPath -PathType Leaf) {
    Assert-NoReparseChain -BaseRoot $ResolvedRoot -TargetPath $configPath
    $configShaBefore = Get-FileHashHex -FilePath $configPath
    $originalConfig = [System.IO.File]::ReadAllText($configPath, $Utf8NoBom)
    $editResult = Update-ConfigTomlContent -OriginalText $originalConfig
    $updatedConfigText = $editResult.text
    $configChanges = @($editResult.changes)
}

if ($DryRun) {
    $summary = [ordered]@{
        ok             = $true
        dry_run        = $true
        root           = $ResolvedRoot
        planned_files  = $allMoves.Count
        config_changes = $configChanges
        moves          = $allMoves
    }
    [Console]::Out.WriteLine(($summary | ConvertTo-Json -Depth 6))
    exit 0
}

$timestamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssZ')
$backupDir = Join-Path -Path $ResolvedRoot -ChildPath ("backups\migrate-runtime-layout-{0}" -f $timestamp)
if ($allMoves.Count -gt 0 -or $configChanges.Count -gt 0) {
    New-Item -ItemType Directory -Path $backupDir -Force | Out-Null
    if ($null -ne $configShaBefore) {
        Copy-Item -LiteralPath $configPath -Destination (Join-Path $backupDir 'config.toml') -Force
    }
}

$movedCount = 0
$skippedCount = 0
$manifestEntries = New-Object System.Collections.Generic.List[object]
$completedMoves = New-Object System.Collections.Generic.List[object]
$configUpdated = $false

try {
    foreach ($entry in $allMoves) {
        $srcFull = Join-Path -Path $ResolvedRoot -ChildPath ($entry.source_rel.Replace('/', '\'))
        $dstFull = Join-Path -Path $ResolvedRoot -ChildPath ($entry.target_rel.Replace('/', '\'))
        $dstParent = [System.IO.Path]::GetDirectoryName($dstFull)
        if ($entry.action -eq 'skip_identical') {
            Remove-Item -LiteralPath $srcFull -Force
            $skippedCount++
            $manifestEntries.Add($entry)
            $completedMoves.Add([ordered]@{
                action   = 'skip_identical'
                src_full = $srcFull
                dst_full = $dstFull
            })
            continue
        }
        if (-not (Test-Path -LiteralPath $dstParent)) {
            New-Item -ItemType Directory -Path $dstParent -Force | Out-Null
        }
        Assert-NoReparseChain -BaseRoot $ResolvedRoot -TargetPath $dstParent
        Move-Item -LiteralPath $srcFull -Destination $dstFull
        $completedMoves.Add([ordered]@{
            action   = 'move'
            src_full = $srcFull
            dst_full = $dstFull
        })
        $postSha = Get-FileHashHex -FilePath $dstFull
        if ($postSha -ne $entry.sha256) {
            throw ("HASH_MISMATCH: SHA-256 mismatch after moving {0} -> {1}" -f $entry.source_rel, $entry.target_rel)
        }
        $movedCount++
        $manifestEntries.Add($entry)
    }

    if ($configChanges.Count -gt 0 -and $null -ne $updatedConfigText) {
        Write-Utf8Atomic -DestinationPath $configPath -Content $updatedConfigText
        $configUpdated = $true
    }
}
catch {
    $failureMessage = $_.Exception.Message
    Write-Diag ("Rolling back {0} completed migration step(s) due to error: {1}" -f $completedMoves.Count, $failureMessage)
    for ($idx = $completedMoves.Count - 1; $idx -ge 0; $idx--) {
        $op = $completedMoves[$idx]
        try {
            $origParent = [System.IO.Path]::GetDirectoryName($op.src_full)
            if (-not (Test-Path -LiteralPath $origParent)) {
                New-Item -ItemType Directory -Path $origParent -Force | Out-Null
            }
            if ($op.action -eq 'move' -and (Test-Path -LiteralPath $op.dst_full)) {
                Move-Item -LiteralPath $op.dst_full -Destination $op.src_full -Force
            }
            elseif ($op.action -eq 'skip_identical' -and (Test-Path -LiteralPath $op.dst_full) -and -not (Test-Path -LiteralPath $op.src_full)) {
                Copy-Item -LiteralPath $op.dst_full -Destination $op.src_full -Force
            }
        }
        catch {
            Write-Diag ("Rollback warning for {0}: {1}" -f $op.src_full, $_.Exception.Message)
        }
    }
    if ($configUpdated -and $null -ne $configShaBefore) {
        $cfgBackup = Join-Path -Path $backupDir -ChildPath 'config.toml'
        if (Test-Path -LiteralPath $cfgBackup) {
            try {
                Copy-Item -LiteralPath $cfgBackup -Destination $configPath -Force
            }
            catch {
                Write-Diag ("Rollback warning restoring config.toml: {0}" -f $_.Exception.Message)
            }
        }
    }
    $errCode = if ($failureMessage -like 'HASH_MISMATCH:*') { 'HASH_MISMATCH' } else { 'MIGRATION_FAILED' }
    $errExit = if ($errCode -eq 'HASH_MISMATCH') { 5 } else { 6 }
    Fail-Script -ExitCode $errExit -Code $errCode -Message $failureMessage
}

if ($allMoves.Count -gt 0 -or $configChanges.Count -gt 0) {
    $manifest = [ordered]@{
        schema_version      = 1
        migrated_at_utc     = $timestamp
        config_sha256_prior = $configShaBefore
        config_changes      = $configChanges
        files               = $manifestEntries
    }
    Write-Utf8Atomic -DestinationPath (Join-Path $backupDir 'manifest.sha256.json') -Content ($manifest | ConvertTo-Json -Depth 6)
}

foreach ($legacyDir in @('app', 'cli', 'bin', 'firefox\app', 'firefox\profiles', 'firefox', 'components', 'proxy\runtime\state\usage', 'proxy\runtime\hotspot', 'proxy\runtime\state', 'proxy\runtime', 'proxy')) {
    Remove-EmptyDirectoryTree -DirPath (Join-Path -Path $ResolvedRoot -ChildPath $legacyDir)
}

$result = [ordered]@{
    ok             = $true
    dry_run        = $false
    root           = $ResolvedRoot
    moved_files    = $movedCount
    skipped_files  = $skippedCount
    backup_dir     = if ($allMoves.Count -gt 0 -or $configChanges.Count -gt 0) { $backupDir } else { $null }
    config_changes = $configChanges
}
[Console]::Out.WriteLine(($result | ConvertTo-Json -Depth 6))
exit 0
