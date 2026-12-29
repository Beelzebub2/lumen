param(
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [Parameter(Mandatory = $true)]
    [string]$ExePath,
    [Parameter(Mandatory = $true)]
    [string]$PackageName,
    [Parameter(Mandatory = $true)]
    [string]$Publisher,
    [Parameter(Mandatory = $true)]
    [string]$PublisherDisplayName,
    [string]$Version = "1.15.0.0",
    [string]$DisplayName = "PhoneDeskSync",
    [string]$IconSvg = "",
    [string]$BannerSvg = "",
    [string]$Inkscape = "inkscape"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..\..")
$ExePath = (Resolve-Path $ExePath).Path
if ([string]::IsNullOrWhiteSpace($IconSvg)) {
    $IconSvg = Join-Path $RepoRoot "website\assets\icon.svg"
}
$IconSvg = (Resolve-Path $IconSvg).Path

$SdkBin = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\10.0.*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty DirectoryName
if (-not $SdkBin) { throw "Windows SDK makeappx.exe not found." }
$MakeAppx = Join-Path $SdkBin "makeappx.exe"
$MakePri = Join-Path $SdkBin "makepri.exe"
if (-not (Test-Path $MakePri)) { throw "Windows SDK makepri.exe not found in $SdkBin." }

if (-not (Get-Command $Inkscape -ErrorAction SilentlyContinue)) {
    $DefaultInkscape = "C:\Program Files\Inkscape\bin\inkscape.com"
    if (Test-Path $DefaultInkscape) {
        $Inkscape = $DefaultInkscape
    } else {
        throw "Inkscape not found. Pass -Inkscape <path>."
    }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$Stage = Join-Path $OutDir "_store-msix-stage"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
$Assets = Join-Path $Stage "Assets"
New-Item -ItemType Directory -Force -Path $Assets | Out-Null

function Render-Icon([string]$Dst, [int]$Width, [int]$Height, [double]$BgOpacity = 0) {
    $args = @($IconSvg, "--export-type=png", "--export-background-opacity=$BgOpacity", "--export-width=$Width", "--export-height=$Height", "--export-filename=$Dst")
    if ($BgOpacity -gt 0) { $args += "--export-background=#05050B" }
    & $Inkscape @args 2>&1 | Out-Null
    if (-not (Test-Path $Dst)) { throw "Failed to render $Dst" }
}

# Store logo (MRT-qualified only so makepri.exe does not hit duplicate resource errors)
foreach ($pair in @(@("scale-100", 50), @("scale-125", 63), @("scale-150", 75), @("scale-200", 100), @("scale-400", 200))) {
    Render-Icon (Join-Path $Assets "StoreLogo.$($pair[0]).png") $pair[1] $pair[1] 1
}

# Square44x44Logo + targetsize/unplated taskbar icons (transparent, MRT-qualified only)
foreach ($pair in @(@("scale-100", 44), @("scale-125", 55), @("scale-150", 66), @("scale-200", 88), @("scale-400", 176))) {
    Render-Icon (Join-Path $Assets "Square44x44Logo.$($pair[0]).png") $pair[1] $pair[1] 0
}
foreach ($sz in @(16, 24, 32, 48, 256)) {
    $base = Join-Path $Assets "Square44x44Logo.targetsize-$sz.png"
    Render-Icon $base $sz $sz 0
    Copy-Item $base (Join-Path $Assets "Square44x44Logo.targetsize-$($sz)_altform-unplated.png") -Force
    Copy-Item $base (Join-Path $Assets "Square44x44Logo.targetsize-$($sz)_altform-lightunplated.png") -Force
}

# Square150x150Logo & Square310x310Logo (padded on #05050B tile)
Add-Type -AssemblyName System.Drawing
$TileBase = Join-Path $OutDir "_tile-512.png"
Render-Icon $TileBase 512 512 0
function Save-PaddedTile([string]$Dst, [int]$W, [int]$H, [double]$IconFrac = 0.62) {
    $src = [System.Drawing.Bitmap]::FromFile($TileBase)
    try {
        $bmp = New-Object System.Drawing.Bitmap $W, $H
        try {
            $g = [System.Drawing.Graphics]::FromImage($bmp)
            try {
                $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                $g.Clear([System.Drawing.Color]::FromArgb(255, 5, 5, 11))
                $side = [int]([Math]::Min($W, $H) * $IconFrac)
                $dx = [int](($W - $side) / 2)
                $dy = [int](($H - $side) / 2)
                $g.DrawImage($src, $dx, $dy, $side, $side)
            } finally { $g.Dispose() }
            $bmp.Save($Dst, [System.Drawing.Imaging.ImageFormat]::Png)
        } finally { $bmp.Dispose() }
    } finally { $src.Dispose() }
}

foreach ($pair in @(@("Square150x150Logo.scale-100.png", 150, 150), @("Square150x150Logo.scale-125.png", 188, 188), @("Square150x150Logo.scale-150.png", 225, 225), @("Square150x150Logo.scale-200.png", 300, 300), @("Square150x150Logo.scale-400.png", 600, 600), @("Square310x310Logo.scale-100.png", 310, 310), @("Square310x310Logo.scale-200.png", 620, 620))) {
    Save-PaddedTile (Join-Path $Assets $pair[0]) $pair[1] $pair[2]
}

# Wide310x150Logo (MRT-qualified only)
if (-not [string]::IsNullOrWhiteSpace($BannerSvg) -and (Test-Path $BannerSvg)) {
    foreach ($pair in @(@("Wide310x150Logo.scale-100.png", 310, 150), @("Wide310x150Logo.scale-200.png", 620, 300))) {
        & $Inkscape $BannerSvg --export-type=png --export-background=#05050B --export-background-opacity=1 "--export-width=$($pair[1])" "--export-height=$($pair[2])" "--export-filename=$(Join-Path $Assets $pair[0])" 2>&1 | Out-Null
    }
} else {
    foreach ($pair in @(@("Wide310x150Logo.scale-100.png", 310, 150), @("Wide310x150Logo.scale-200.png", 620, 300))) {
        Save-PaddedTile (Join-Path $Assets $pair[0]) $pair[1] $pair[2] 0.66
    }
}
Remove-Item -Force -ErrorAction SilentlyContinue $TileBase

$ExeName = "PhoneDeskSync.exe"
Copy-Item $ExePath (Join-Path $Stage $ExeName) -Force

$EscPkgName = [System.Security.SecurityElement]::Escape($PackageName)
$EscPub = [System.Security.SecurityElement]::Escape($Publisher)
$EscPubDisplay = [System.Security.SecurityElement]::Escape($PublisherDisplayName)
$EscDisplay = [System.Security.SecurityElement]::Escape($DisplayName)

$Manifest = @"
<?xml version="1.0" encoding="utf-8"?>
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  xmlns:desktop="http://schemas.microsoft.com/appx/manifest/desktop/windows10"
  xmlns:desktop3="http://schemas.microsoft.com/appx/manifest/desktop/windows10/3"
  xmlns:cloudfiles2="http://schemas.microsoft.com/appx/manifest/cloudfiles/windows10/2"
  xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
  IgnorableNamespaces="uap rescap desktop desktop3 cloudfiles2 com">
  <Identity Name="$EscPkgName" Publisher="$EscPub" Version="$Version" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>$EscDisplay</DisplayName>
    <PublisherDisplayName>$EscPubDisplay</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>
  <Resources>
    <Resource Language="en-US" />
  </Resources>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.22621.0" MaxVersionTested="10.0.26100.0" />
  </Dependencies>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
  </Capabilities>
  <Applications>
    <Application Id="PhoneDeskSync" Executable="$ExeName" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements
        DisplayName="$EscDisplay"
        Description="Sync notifications, clipboard, files, photos, media, and remote screen control between Android and Windows."
        BackgroundColor="#05050B"
        Square150x150Logo="Assets\Square150x150Logo.png"
        Square44x44Logo="Assets\Square44x44Logo.png">
        <uap:DefaultTile Wide310x150Logo="Assets\Wide310x150Logo.png" Square310x310Logo="Assets\Square310x310Logo.png" />
      </uap:VisualElements>
      <Extensions>
        <desktop:Extension Category="windows.startupTask" Executable="$ExeName" EntryPoint="Windows.FullTrustApplication">
          <desktop:StartupTask TaskId="PhoneDeskSyncStartup" Enabled="false" DisplayName="$EscDisplay" />
        </desktop:Extension>
        <desktop3:Extension Category="windows.cloudFiles">
          <desktop3:CloudFiles>
            <desktop3:CustomStateHandler Clsid="20000000-0000-0000-0000-000000000001" />
            <desktop3:ThumbnailProviderHandler Clsid="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E46" />
            <desktop3:ExtendedPropertyHandler Clsid="20000000-0000-0000-0000-000000000001" />
            <desktop3:BannersHandler Clsid="20000000-0000-0000-0000-000000000001" />
            <cloudfiles2:StorageProviderStatusUISourceFactory Clsid="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E45" />
            <desktop3:CloudFilesContextMenus />
          </desktop3:CloudFiles>
        </desktop3:Extension>
        <com:Extension Category="windows.comServer">
          <com:ComServer>
            <com:ExeServer Executable="$ExeName" Arguments="--background" DisplayName="$EscDisplay Explorer Status UI">
              <com:Class Id="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E45" />
              <com:Class Id="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E46" />
            </com:ExeServer>
          </com:ComServer>
        </com:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>
"@
[IO.File]::WriteAllText((Join-Path $Stage "AppxManifest.xml"), $Manifest, (New-Object Text.UTF8Encoding $false))

$PriConfig = Join-Path $OutDir "_priconfig.xml"
& $MakePri createconfig /cf $PriConfig /dq en-US /o
if ($LASTEXITCODE -ne 0) { throw "makepri createconfig failed with exit code $LASTEXITCODE" }
& $MakePri new /pr $Stage /cf $PriConfig /mn (Join-Path $Stage "AppxManifest.xml") /of (Join-Path $Stage "resources.pri") /o
if ($LASTEXITCODE -ne 0) { throw "makepri new failed with exit code $LASTEXITCODE" }

$MsixPath = Join-Path $OutDir "PhoneDeskSync_${Version}_x64.msix"
& $MakeAppx pack /d $Stage /p $MsixPath /o
if ($LASTEXITCODE -ne 0) { throw "makeappx failed with exit code $LASTEXITCODE" }
Remove-Item -Force -ErrorAction SilentlyContinue $PriConfig
Remove-Item -Recurse -Force $Stage
Write-Host "Store MSIX: $MsixPath ($((Get-Item $MsixPath).Length) bytes)"
