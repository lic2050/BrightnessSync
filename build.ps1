$ErrorActionPreference = "Stop"

$csc = "C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if (-not (Test-Path $csc)) {
    throw "csc.exe not found at $csc"
}

$binDir = Join-Path $PSScriptRoot "bin"
$distDir = Join-Path $PSScriptRoot "dist"
if (-not (Test-Path $binDir)) { New-Item -ItemType Directory -Path $binDir | Out-Null }
if (-not (Test-Path $distDir)) { New-Item -ItemType Directory -Path $distDir | Out-Null }

# 1. 生成多尺寸应用图标 (PNG-in-ICO: 32, 48, 256)
$iconPath = Join-Path $binDir "BrightnessSync.ico"
Add-Type -AssemblyName System.Drawing
$sizes = @(32, 48, 256)
$pngBuffers = @()
foreach ($sz in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap($sz, $sz)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.Clear([System.Drawing.Color]::Transparent)

    # 圆角渐变蓝背景
    $pad = [float]($sz * 0.06)
    $w = [float]($sz - $pad * 2)
    $rad = [float]($sz * 0.22)
    $d = $rad * 2
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc($pad, $pad, $d, $d, 180, 90)
    $path.AddArc($pad + $w - $d, $pad, $d, $d, 270, 90)
    $path.AddArc($pad + $w - $d, $pad + $w - $d, $d, $d, 0, 90)
    $path.AddArc($pad, $pad + $w - $d, $d, $d, 90, 90)
    $path.CloseAllFigures()

    $rect = New-Object System.Drawing.RectangleF($pad, $pad, $w, $w)
    $bgBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        $rect,
        [System.Drawing.Color]::FromArgb(14, 122, 224),
        [System.Drawing.Color]::FromArgb(0, 78, 162),
        [System.Drawing.Drawing2D.LinearGradientMode]::ForwardDiagonal)
    $g.FillPath($bgBrush, $path)

    # 金色太阳核心与光芒
    $cx = [float]($sz / 2.0)
    $cy = [float]($sz / 2.0)
    $r = [float]($sz * 0.30)
    $gold = [System.Drawing.Color]::FromArgb(255, 214, 72)
    $sunBrush = New-Object System.Drawing.SolidBrush($gold)
    $sunPen = New-Object System.Drawing.Pen($gold, [float]([Math]::Max(2.0, $sz * 0.065)))
    $sunPen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $sunPen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round

    $coreR = $r * 0.46
    $g.FillEllipse($sunBrush, [float]($cx - $coreR), [float]($cy - $coreR), [float]($coreR * 2), [float]($coreR * 2))
    for ($i = 0; $i -lt 8; $i++) {
        $angle = $i * [Math]::PI / 4.0
        $x1 = [float]($cx + [Math]::Cos($angle) * ($r * 0.72))
        $y1 = [float]($cy + [Math]::Sin($angle) * ($r * 0.72))
        $x2 = [float]($cx + [Math]::Cos($angle) * $r)
        $y2 = [float]($cy + [Math]::Sin($angle) * $r)
        $g.DrawLine($sunPen, $x1, $y1, $x2, $y2)
    }

    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $pngBuffers += ,($ms.ToArray())

    $ms.Dispose(); $sunPen.Dispose(); $sunBrush.Dispose(); $bgBrush.Dispose(); $path.Dispose(); $g.Dispose(); $bmp.Dispose()
}

$icoStream = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter($icoStream)
$bw.Write([UInt16]0)                   # Reserved
$bw.Write([UInt16]1)                   # Type: Icon
$bw.Write([UInt16]$sizes.Count)        # Image count
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $sz = $sizes[$i]
    $data = $pngBuffers[$i]
    $bw.Write([byte]($(if ($sz -ge 256) { 0 } else { $sz })))
    $bw.Write([byte]($(if ($sz -ge 256) { 0 } else { $sz })))
    $bw.Write([byte]0)                 # Color palette
    $bw.Write([byte]0)                 # Reserved
    $bw.Write([UInt16]1)               # Planes
    $bw.Write([UInt16]32)              # BitCount
    $bw.Write([UInt32]$data.Length)    # BytesInRes
    $bw.Write([UInt32]$offset)         # ImageOffset
    $offset += $data.Length
}
foreach ($data in $pngBuffers) { $bw.Write($data) }
$bw.Flush()
[System.IO.File]::WriteAllBytes($iconPath, $icoStream.ToArray())
$bw.Dispose(); $icoStream.Dispose()

# 2. 编译主程序 BrightnessSync.exe
$outExe = Join-Path $binDir "BrightnessSync.exe"
$sources = @(
    (Join-Path $PSScriptRoot "AssemblyInfo.cs"),
    (Join-Path $PSScriptRoot "Config.cs"),
    (Join-Path $PSScriptRoot "UiControls.cs"),
    (Join-Path $PSScriptRoot "MonitorController.cs"),
    (Join-Path $PSScriptRoot "SystemBrightnessBridge.cs"),
    (Join-Path $PSScriptRoot "OsdForm.cs"),
    (Join-Path $PSScriptRoot "MainForm.cs"),
    (Join-Path $PSScriptRoot "Program.cs")
)

& $csc `
    /nologo `
    /target:winexe `
    /platform:x64 `
    /optimize+ `
    /win32icon:$iconPath `
    /out:$outExe `
    /reference:System.dll `
    /reference:System.Drawing.dll `
    /reference:System.Windows.Forms.dll `
    /reference:System.Management.dll `
    /reference:System.Runtime.Serialization.dll `
    /reference:System.Xml.dll `
    @sources

if ($LASTEXITCODE -ne 0) {
    throw "BrightnessSync compilation failed with exit code $LASTEXITCODE"
}
Write-Host "Built app: $outExe"

# 3. 打包单文件安装程序 BrightnessSyncSetup.exe
$setupExe = Join-Path $distDir "BrightnessSyncSetup.exe"
$installerSrc = Join-Path $PSScriptRoot "installer\InstallerProgram.cs"

& $csc `
    /nologo `
    /target:winexe `
    /platform:x64 `
    /optimize+ `
    /win32icon:$iconPath `
    /resource:"$outExe,BrightnessSync.exe" `
    /out:$setupExe `
    /reference:System.dll `
    /reference:System.Drawing.dll `
    /reference:System.Windows.Forms.dll `
    $installerSrc

if ($LASTEXITCODE -ne 0) {
    throw "Installer compilation failed with exit code $LASTEXITCODE"
}
Write-Host "Built installer: $setupExe"
