[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$source = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\runtime\app\Antigravity.exe'))
if (-not (Test-Path -LiteralPath $source)) {
  $source = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\app\Antigravity.exe'))
}
if ((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash -ine '924dd2271ef753c736c416b0d33ad3a179f7fc995511ffbf4b658b7db9258cfb') { throw 'Official icon source changed; re-inspect PE resources first.' }
$assetDir = Join-Path $PSScriptRoot 'assets'
New-Item -ItemType Directory -Force -Path $assetDir | Out-Null
# RT_GROUP_ICON 1, language 1033: original 256px PNG from the verified official PE.
$stream = [IO.File]::OpenRead($source)
try {
  $null = $stream.Seek(245342936, [IO.SeekOrigin]::Begin)
  $original = New-Object byte[] 29287
  if ($stream.Read($original, 0, $original.Length) -ne $original.Length) { throw 'Incomplete icon resource.' }
} finally { $stream.Dispose() }
$sha = [Security.Cryptography.SHA256]::Create()
try { $digest = -join ($sha.ComputeHash($original) | ForEach-Object { $_.ToString('x2') }) } finally { $sha.Dispose() }
if ($digest -cne '71aedde96ff645bc6137e9bf073280716919dc414f31fbe11a1b5282519a0a2b') { throw 'Official icon resource digest mismatch.' }
$input = New-Object IO.MemoryStream(,$original)
$image = [Drawing.Image]::FromStream($input)
$large = New-Object Drawing.Bitmap(1024,1024,[Drawing.Imaging.PixelFormat]::Format32bppArgb)
$graphics = [Drawing.Graphics]::FromImage($large)
try {
  $graphics.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $graphics.DrawImage($image, 0, 0, 1024, 1024)
  $badge = New-Object Drawing.SolidBrush([Drawing.ColorTranslator]::FromHtml('#53D9C7'))
  $ink = New-Object Drawing.SolidBrush([Drawing.ColorTranslator]::FromHtml('#12352F'))
  $outline = New-Object Drawing.Pen([Drawing.ColorTranslator]::FromHtml('#E1FFF7'),14)
  $link = New-Object Drawing.Pen([Drawing.ColorTranslator]::FromHtml('#12352F'),34)
  $link.StartCap = [Drawing.Drawing2D.LineCap]::Round
  $link.EndCap = [Drawing.Drawing2D.LineCap]::Round
  try {
    $graphics.FillEllipse($badge,24,638,356,356)
    $graphics.DrawEllipse($outline,24,638,356,356)
    $graphics.DrawLine($link,126,816,278,816)
    $graphics.FillEllipse($ink,94,784,64,64)
    $graphics.FillEllipse($ink,246,784,64,64)
  } finally { $badge.Dispose(); $ink.Dispose(); $outline.Dispose(); $link.Dispose() }
} finally { $graphics.Dispose(); $image.Dispose(); $input.Dispose() }
$icons = @()
try {
  foreach ($size in 16,24,32,48,64,128,256) {
    $bitmap = New-Object Drawing.Bitmap($size,$size,[Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bitmap)
    $png = New-Object IO.MemoryStream
    try {
      $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $g.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
      $g.DrawImage($large,0,0,$size,$size)
      $bitmap.Save($png,[Drawing.Imaging.ImageFormat]::Png)
      $icons += [pscustomobject]@{Size=$size;Bytes=$png.ToArray()}
      if ($size -eq 256) { [IO.File]::WriteAllBytes((Join-Path $assetDir 'panel.png'),$png.ToArray()) }
    } finally { $g.Dispose(); $bitmap.Dispose(); $png.Dispose() }
  }
} finally { $large.Dispose() }
$ico = [IO.File]::Create((Join-Path $assetDir 'panel.ico'))
$writer = New-Object IO.BinaryWriter($ico)
try {
  $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]$icons.Count)
  $offset = 6 + 16 * $icons.Count
  foreach ($entry in $icons) {
    $encoded = $entry.Size % 256
    $writer.Write([byte]$encoded); $writer.Write([byte]$encoded)
    $writer.Write([byte]0); $writer.Write([byte]0)
    $writer.Write([uint16]1); $writer.Write([uint16]32)
    $writer.Write([uint32]$entry.Bytes.Length); $writer.Write([uint32]$offset)
    $offset += $entry.Bytes.Length
  }
  foreach ($entry in $icons) { $writer.Write([byte[]]$entry.Bytes) }
} finally { $writer.Dispose(); $ico.Dispose() }
'icon_assets=PASS'
'icon_sizes=16,24,32,48,64,128,256'
'badge=lower-left,teal,linked-nodes'
