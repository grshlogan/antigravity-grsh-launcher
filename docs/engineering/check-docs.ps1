[CmdletBinding()]
param(
    [string]$BaselinePath,
    [string]$ReportPath,
    [string]$CnMirrorRoot
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)
$projectRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$rootPrefix = $projectRoot.TrimEnd([char[]]@('\', '/')) + [IO.Path]::DirectorySeparatorChar
$docRoot = Join-Path $projectRoot 'docs'
$indexPath = Join-Path $docRoot 'index.md'
$excludedDocPrefixes = @('docs/tasks/', 'docs/handoff/')
$requiredRootMarkdown = @(
    'README.md',
    'AGENTS.md',
    'CLAUDE.md',
    'PROJECT_OVERVIEW.md',
    'THIRD_PARTY_NOTICES.md',
    'gui/README.md',
    'script/README.md'
)
$requiredDocDirs = @(
    'product',
    'plan',
    'identity',
    'architecture',
    'design',
    'decisions',
    'engineering',
    'runbooks',
    'research',
    'release'
)

$issues = [System.Collections.Generic.List[string]]::new()
$graph = @{}
$linkCount = 0

function Get-RelativeName([string]$BasePrefix, [string]$Path) {
    if (-not $Path.StartsWith($BasePrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Path is outside base root: $Path"
    }
    return $Path.Substring($BasePrefix.Length).Replace('\', '/')
}

function Test-ExcludedWorkflowPath([string]$Relative) {
    foreach ($prefix in $excludedDocPrefixes) {
        if ($Relative.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            return $true
        }
    }
    return $false
}

function Remove-FencedCode([string]$Text) {
    $lines = $Text -split '\r?\n'
    $out = [System.Collections.Generic.List[string]]::new()
    $inFence = $false
    foreach ($line in $lines) {
        if ($line -match '^\s*```') {
            $inFence = -not $inFence
            continue
        }
        if (-not $inFence) { $out.Add($line) }
    }
    return ($out -join "`n")
}

function Test-DocContent([string]$Label, [string]$Text, [string]$Scope) {
    if (($Text -split '\r?\n').Count -gt 500) {
        $issues.Add("${Scope}document exceeds 500 lines: $Label")
    }
    if ($Text -match '(?im)\b(?:TBD|TODO|FIXME|To be created|To be verified)\b|<(?:option|topic|identity-id)>') {
        $issues.Add("${Scope}template placeholder found: $Label")
    }
    if ($Text -match '(?i)\b[A-Z]:[\\/]|file://|skill://|Skill_OPS|[\\/]skills[\\/]') {
        $issues.Add("${Scope}machine-local or skill-internal path in shared document: $Label")
    }
    if ($Text -match '(?i)\b(?:\d{1,3}\.){3}\d{1,3}:\d{2,5}\b') {
        $issues.Add("${Scope}IP:Port literal in shared document: $Label")
    }
    if ($Text -match '(?i)Authorization\s*:\s*Bearer\s+[A-Za-z0-9._~-]{16,}|-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----|(?:password|private-key|client-secret|uuid)\s*[:=]\s*["''][A-Za-z0-9+/_=-]{16,}') {
        $issues.Add("${Scope}possible secret in document: $Label")
    }
    if ($Text -match '(?i)\bVMRack\b') {
        $issues.Add("${Scope}personal relay vendor name found: $Label")
    }
}

function Test-ForbiddenLinkTarget([string]$RawTarget, [string]$Label, [string]$Scope) {
    $norm = $RawTarget.Replace('\', '/')
    if ($norm -match '(?i)(?:^|/)learn(?:/|$)|firefox/app/distribution/policies\.json|(?:^|/)docs/(?:tasks|handoff)(?:/|$)') {
        $issues.Add("${Scope}forbidden link target in ${Label}: $RawTarget")
        return $true
    }
    return $false
}

# Validate root .gitignore excludes untracked local workflow directories
$gitignorePath = Join-Path $projectRoot '.gitignore'
if (-not (Test-Path -LiteralPath $gitignorePath -PathType Leaf)) {
    $issues.Add('root .gitignore is missing')
} else {
    $giLines = @(Get-Content -LiteralPath $gitignorePath -Encoding UTF8 | ForEach-Object { $_.Trim() })
    foreach ($entry in @('/docs/tasks/', '/docs/handoff/')) {
        if ($giLines -notcontains $entry) {
            $issues.Add("root .gitignore is missing required ignore rule: $entry")
        }
    }
}

# Collect tracked Markdown files (excluding docs/tasks/ and docs/handoff/)
$scanFiles = [System.Collections.Generic.List[string]]::new()
foreach ($rel in $requiredRootMarkdown) {
    $full = Join-Path $projectRoot ($rel -replace '/', [IO.Path]::DirectorySeparatorChar)
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        $issues.Add("required root markdown file missing: $rel")
    } else {
        $scanFiles.Add((Resolve-Path -LiteralPath $full).Path)
    }
}

if (Test-Path -LiteralPath $docRoot -PathType Container) {
    $docMdFiles = @(Get-ChildItem -LiteralPath $docRoot -Recurse -File -Filter '*.md' | Where-Object {
        $rel = Get-RelativeName $rootPrefix $_.FullName
        -not (Test-ExcludedWorkflowPath $rel)
    })
    foreach ($item in $docMdFiles) {
        $scanFiles.Add($item.FullName)
    }
} else {
    $issues.Add('docs directory is missing')
}
$scanFiles = @($scanFiles | Sort-Object -Unique)
$mainRelativeSet = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)

foreach ($file in $scanFiles) {
    $relative = Get-RelativeName $rootPrefix $file
    [void]$mainRelativeSet.Add($relative)
    $text = Get-Content -LiteralPath $file -Raw -Encoding UTF8
    Test-DocContent -Label $relative -Text $text -Scope ''

    $targets = [System.Collections.Generic.List[string]]::new()
    $linkText = Remove-FencedCode $text
    foreach ($match in [regex]::Matches($linkText, '\[[^\]]*\]\(([^)]+)\)')) {
        $raw = $match.Groups[1].Value.Trim().Trim('<', '>')
        if ($raw -match '^(?i:https?://|mailto:|#)') { continue }
        $target = [Uri]::UnescapeDataString(($raw -split '[?#]', 2)[0])
        if (-not $target) { continue }
        if (Test-ForbiddenLinkTarget -RawTarget $target -Label $relative -Scope '') { continue }
        $linkCount++
        $resolved = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $file) $target))
        if (-not $resolved.StartsWith($rootPrefix, [StringComparison]::OrdinalIgnoreCase)) {
            $issues.Add("link leaves project root in ${relative}: $target")
        } elseif (-not (Test-Path -LiteralPath $resolved)) {
            $issues.Add("broken link in ${relative}: $target")
        } else {
            $resolvedRel = Get-RelativeName $rootPrefix $resolved
            if (Test-ExcludedWorkflowPath $resolvedRel) {
                $issues.Add("link targets excluded workflow path in ${relative}: $resolvedRel")
            } else {
                $targets.Add($resolved)
            }
        }
    }
    $graph[$file] = $targets.ToArray()
}

# Verify tracked docs subdirectories contain AGENTS.md
$docDirectories = @()
if (Test-Path -LiteralPath $docRoot -PathType Container) {
    $docDirectories = @(Get-ChildItem -LiteralPath $docRoot -Directory -Recurse | Where-Object {
        $rel = (Get-RelativeName $rootPrefix $_.FullName) + '/'
        -not (Test-ExcludedWorkflowPath $rel)
    })
    foreach ($directory in $docDirectories) {
        $relative = Get-RelativeName $rootPrefix $directory.FullName
        if (-not (Test-Path -LiteralPath (Join-Path $directory.FullName 'AGENTS.md') -PathType Leaf)) {
            $issues.Add("documentation directory lacks AGENTS.md: $relative")
        }
    }
}
foreach ($name in $requiredDocDirs) {
    if (-not (Test-Path -LiteralPath (Join-Path $docRoot "$name/AGENTS.md") -PathType Leaf)) {
        $issues.Add("required directory rule missing: docs/$name/AGENTS.md")
    }
}

# Reachability check from docs/index.md
if (-not (Test-Path -LiteralPath $indexPath -PathType Leaf)) {
    $issues.Add('docs/index.md is missing')
} else {
    $reachable = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $queue = [System.Collections.Generic.Queue[string]]::new()
    $queue.Enqueue((Resolve-Path -LiteralPath $indexPath).Path)
    while ($queue.Count -gt 0) {
        $next = $queue.Dequeue()
        if (-not $reachable.Add($next)) { continue }
        if ($graph.ContainsKey($next)) {
            foreach ($target in $graph[$next]) { $queue.Enqueue($target) }
        }
    }
    foreach ($file in $scanFiles) {
        if (-not $reachable.Contains($file)) {
            $issues.Add("document is unreachable from docs/index.md: $(Get-RelativeName $rootPrefix $file)")
        }
    }
}

# Optional Simplified Chinese mirror parity and content validation
$mirrorScannedCount = 0
if ($CnMirrorRoot) {
    if (-not (Test-Path -LiteralPath $CnMirrorRoot -PathType Container)) {
        $issues.Add("CN mirror root does not exist: $CnMirrorRoot")
    } else {
        $mirrorRootResolved = (Resolve-Path -LiteralPath $CnMirrorRoot).Path
        $mirrorPrefix = $mirrorRootResolved.TrimEnd([char[]]@('\', '/')) + [IO.Path]::DirectorySeparatorChar
        $mirrorAllFiles = @(Get-ChildItem -LiteralPath $mirrorRootResolved -Recurse -File)
        $mirrorRelSet = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)

        foreach ($mFile in $mirrorAllFiles) {
            $mRel = Get-RelativeName $mirrorPrefix $mFile.FullName
            if (Test-ExcludedWorkflowPath $mRel) {
                $issues.Add("[CN] excluded workflow file leaked into mirror: $mRel")
                continue
            }
            if ($mRel -match '(?i)\.ps1$') {
                $issues.Add("[CN] PowerShell script must not be placed in CN mirror: $mRel")
                continue
            }
            if ($mFile.Extension -ieq '.md') {
                $mirrorScannedCount++
                [void]$mirrorRelSet.Add($mRel)
                $mText = Get-Content -LiteralPath $mFile.FullName -Raw -Encoding UTF8
                Test-DocContent -Label $mRel -Text $mText -Scope '[CN] '

                $mLinkText = Remove-FencedCode $mText
                foreach ($match in [regex]::Matches($mLinkText, '\[[^\]]*\]\(([^)]+)\)')) {
                    $raw = $match.Groups[1].Value.Trim().Trim('<', '>')
                    if ($raw -match '^(?i:https?://|mailto:|#)') { continue }
                    $target = [Uri]::UnescapeDataString(($raw -split '[?#]', 2)[0])
                    if (-not $target) { continue }
                    if (Test-ForbiddenLinkTarget -RawTarget $target -Label $mRel -Scope '[CN] ') { continue }
                    $resolvedMirror = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $mFile.FullName) $target))
                    if (-not $resolvedMirror.StartsWith($mirrorPrefix, [StringComparison]::OrdinalIgnoreCase)) {
                        $issues.Add("[CN] link leaves mirror root in ${mRel}: $target")
                        continue
                    }
                    if ($target -match '(?i)\.md$') {
                        if (-not (Test-Path -LiteralPath $resolvedMirror)) {
                            $issues.Add("[CN] broken markdown link in ${mRel}: $target")
                        }
                    } else {
                        $resolvedRel = Get-RelativeName $mirrorPrefix $resolvedMirror
                        $repoAsset = Join-Path $projectRoot ($resolvedRel -replace '/', [IO.Path]::DirectorySeparatorChar)
                        if (-not (Test-Path -LiteralPath $resolvedMirror) -and -not (Test-Path -LiteralPath $repoAsset)) {
                            $issues.Add("[CN] broken non-markdown link in ${mRel}: $target")
                        }
                    }
                }
            }
        }

        foreach ($rel in ($mainRelativeSet | Sort-Object)) {
            if (-not $mirrorRelSet.Contains($rel)) {
                $issues.Add("[CN] missing mirror file: $rel")
            }
        }
        foreach ($mRel in ($mirrorRelSet | Sort-Object)) {
            if (-not $mainRelativeSet.Contains($mRel)) {
                $issues.Add("[CN] extra mirror file not in main repo: $mRel")
            }
        }
    }
}

# Optional baseline SHA-256 invariance verification
$unchangedCount = 0
if ($BaselinePath) {
    $expectedHashes = @{}
    function Add-BaselineNode($Node) {
        if ($null -eq $Node) { return }
        if ($Node -is [System.Array]) {
            foreach ($child in $Node) { Add-BaselineNode $child }
        } elseif ($Node.PSObject.Properties['Path'] -and $Node.PSObject.Properties['SHA256']) {
            $path = [string]$Node.Path
            $hash = [string]$Node.SHA256
            if ($hash -notmatch '^[A-Fa-f0-9]{64}$') { throw 'Invalid baseline SHA256.' }
            $expectedHashes[$path] = $hash
        } elseif ($Node.PSObject.Properties['value']) {
            Add-BaselineNode $Node.value
        } else {
            throw 'Invalid baseline record.'
        }
    }
    Add-BaselineNode (Get-Content -LiteralPath $BaselinePath -Raw -Encoding UTF8 | ConvertFrom-Json)
    if ($expectedHashes.Count -eq 0) { throw 'Baseline contains no file hashes.' }
    foreach ($path in $expectedHashes.Keys) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            $issues.Add("baseline file is missing: $([IO.Path]::GetFileName($path))")
        } elseif ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $expectedHashes[$path]) {
            $issues.Add("pre-existing file changed: $([IO.Path]::GetFileName($path))")
        } else {
            $unchangedCount++
        }
    }
}

$result = [ordered]@{
    passed = ($issues.Count -eq 0)
    scanned_markdown_files = $scanFiles.Count
    checked_local_links = $linkCount
    scanned_document_directories = $docDirectories.Count
    cn_mirror_markdown_files = $mirrorScannedCount
    unchanged_baseline_files = $unchangedCount
    issues = $issues.ToArray()
}
if ($ReportPath) {
    $parent = Split-Path -Parent $ReportPath
    if ($parent) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
    $result | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $ReportPath -Encoding UTF8
}
$result | ConvertTo-Json -Depth 5
if ($issues.Count -gt 0) { exit 1 }
