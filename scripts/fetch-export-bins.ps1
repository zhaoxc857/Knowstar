<#
.SYNOPSIS
    Fetch pinned Pandoc and Typst binaries for KnowStar M2-D export pipelines.

.DESCRIPTION
    Downloads official release archives for Typst v0.15.1 (Apache-2.0) and
    Pandoc 3.10.1 (GPL-2.0-or-later) and places target-triple suffixed binaries
    into apps/desktop/src-tauri/binaries/. Downloaded executables are gitignored.

.PARAMETER Only
    Which tool(s) to fetch: all | typst | pandoc (default: all).

.PARAMETER Force
    Overwrite existing binaries even if already present and runnable.

.PARAMETER VerifySha256
    Verify downloaded archive SHA256 against pinned checksums when available.
#>
[CmdletBinding()]
param(
    [ValidateSet("all", "typst", "pandoc")]
    [string]$Only = "all",
    [switch]$Force,
    [switch]$VerifySha256
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$TypstVersion = "0.15.1"
$PandocVersion = "3.10.1"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $RepoRoot "apps\desktop\src-tauri\binaries"
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null

$Arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
$TargetTriple = switch ($Arch) {
    "Arm64" { "aarch64-pc-windows-msvc" }
    default { "x86_64-pc-windows-msvc" }
}

$PinnedSha256 = @{
    "typst-x86_64-pc-windows-msvc.zip"   = "19ce3551153c2fe7ee9fa2f95208310c8f4d3209fedb699e0333faf8913f6736"
    "typst-aarch64-pc-windows-msvc.zip"  = "4ab28e1b71ec3184d38d580ab797f499b6770d952b6b19167be5cea5c2662e14"
    "pandoc-3.10.1-windows-x86_64.zip"   = "4725a1883e2171c2e181e6fd45003acb59ca4e9cbe031fdd3b79ef0d697d36aa"
}

function Test-ExistingBinary {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }
    try {
        $null = & $Path --version 2>$null
        return ($LASTEXITCODE -eq 0)
    } catch {
        return $false
    }
}

function Invoke-DownloadWithRetry {
    param(
        [string]$Url,
        [string]$OutFile
    )
    Write-Host "Downloading $Url ..."
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing
}

function Assert-Sha256 {
    param(
        [string]$FilePath,
        [string]$AssetName
    )
    $actual = (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "SHA256 ($AssetName): $actual"
    if ($VerifySha256) {
        $expected = $PinnedSha256[$AssetName]
        if ([string]::IsNullOrWhiteSpace($expected)) {
            Write-Warning "No pinned SHA256 recorded for $AssetName; skipping strict check."
        } elseif ($actual -ne $expected.ToLowerInvariant()) {
            throw "SHA256 mismatch for ${AssetName}: expected $expected, got $actual"
        }
    }
}

$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("knowstar-bins-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempRoot -Force | Out-Null

try {
    if ($Only -in @("all", "typst")) {
        $typstDest = Join-Path $BinDir "typst-$TargetTriple.exe"
        if (-not $Force -and (Test-ExistingBinary -Path $typstDest)) {
            Write-Host "Typst already present and valid at $typstDest"
        } else {
            $asset = "typst-$TargetTriple.zip"
            $url = "https://github.com/typst/typst/releases/download/v$TypstVersion/$asset"
            $zipPath = Join-Path $TempRoot $asset
            $extractDir = Join-Path $TempRoot "typst-extract"

            Invoke-DownloadWithRetry -Url $url -OutFile $zipPath
            Assert-Sha256 -FilePath $zipPath -AssetName $asset

            Expand-Archive -LiteralPath $zipPath -DestinationPath $extractDir -Force
            $found = Get-ChildItem -Path $extractDir -Recurse -Filter "typst.exe" | Select-Object -First 1
            if (-not $found) {
                throw "typst.exe not found inside $asset"
            }
            Copy-Item -LiteralPath $found.FullName -Destination $typstDest -Force
            $ver = (& $typstDest --version | Select-Object -First 1)
            Write-Host "Installed $ver -> $typstDest"
        }
    }

    if ($Only -in @("all", "pandoc")) {
        if ($TargetTriple -eq "aarch64-pc-windows-msvc") {
            Write-Warning "Official Pandoc 3.10.1 does not ship a native Windows arm64 binary; fetching x86_64 binary for emulation."
            $pandocTriple = "x86_64-pc-windows-msvc"
        } else {
            $pandocTriple = $TargetTriple
        }
        $pandocDest = Join-Path $BinDir "pandoc-$pandocTriple.exe"
        if (-not $Force -and (Test-ExistingBinary -Path $pandocDest)) {
            Write-Host "Pandoc already present and valid at $pandocDest"
        } else {
            $asset = "pandoc-$PandocVersion-windows-x86_64.zip"
            $url = "https://github.com/jgm/pandoc/releases/download/$PandocVersion/$asset"
            $zipPath = Join-Path $TempRoot $asset
            $extractDir = Join-Path $TempRoot "pandoc-extract"

            Invoke-DownloadWithRetry -Url $url -OutFile $zipPath
            Assert-Sha256 -FilePath $zipPath -AssetName $asset

            Expand-Archive -LiteralPath $zipPath -DestinationPath $extractDir -Force
            $found = Get-ChildItem -Path $extractDir -Recurse -Filter "pandoc.exe" | Select-Object -First 1
            if (-not $found) {
                throw "pandoc.exe not found inside $asset"
            }
            Copy-Item -LiteralPath $found.FullName -Destination $pandocDest -Force
            $ver = (& $pandocDest --version | Select-Object -First 1)
            Write-Host "Installed $ver -> $pandocDest"
        }
    }
}
finally {
    if (Test-Path -LiteralPath $TempRoot) {
        Remove-Item -LiteralPath $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
