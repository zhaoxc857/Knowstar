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
    Strict mode: also fail when no pinned/explicit SHA256 is available for an asset.
    Note: whenever a pinned or explicit SHA256 hash exists, verification is enforced
    automatically unless -SkipSha256 is set.

.PARAMETER TypstSha256
    Optional explicit SHA256 checksum override for the Typst archive.

.PARAMETER PandocSha256
    Optional explicit SHA256 checksum override for the Pandoc archive.

.PARAMETER SkipSha256
    Explicitly skip SHA256 checksum verification.
#>
[CmdletBinding()]
param(
    [ValidateSet("all", "typst", "pandoc")]
    [string]$Only = "all",
    [switch]$Force,
    [switch]$VerifySha256,
    [string]$TypstSha256 = "",
    [string]$PandocSha256 = "",
    [switch]$SkipSha256
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

Add-Type -AssemblyName System.IO.Compression.FileSystem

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
        [string]$OutFile,
        [int]$MaxAttempts = 4,
        [int]$BaseDelaySeconds = 2
    )
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    for ($attempt = 1; $attempt -le $MaxAttempts; $attempt++) {
        try {
            if (Test-Path -LiteralPath $OutFile) {
                Remove-Item -LiteralPath $OutFile -Force -ErrorAction SilentlyContinue
            }
            Write-Host "Downloading $Url (attempt $attempt/$MaxAttempts) ..."
            Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing -TimeoutSec 120
            return
        } catch {
            if ($attempt -ge $MaxAttempts) {
                throw "Failed to download $Url after $MaxAttempts attempts: $($_.Exception.Message)"
            }
            $delaySeconds = [int]($BaseDelaySeconds * [Math]::Pow(2, $attempt - 1))
            Write-Warning "Download attempt $attempt/$MaxAttempts failed ($($_.Exception.Message)). Retrying in ${delaySeconds}s ..."
            Start-Sleep -Seconds $delaySeconds
        }
    }
}

function Assert-Sha256 {
    param(
        [string]$FilePath,
        [string]$AssetName,
        [string]$ExpectedSha256 = ""
    )
    $actual = (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "SHA256 ($AssetName): $actual"
    if ($SkipSha256) {
        Write-Warning "Skipping SHA256 verification for $AssetName (-SkipSha256)."
        return
    }

    $expected = ""
    if (-not [string]::IsNullOrWhiteSpace($ExpectedSha256)) {
        $expected = $ExpectedSha256.Trim().ToLowerInvariant()
    } elseif ($PinnedSha256.ContainsKey($AssetName) -and -not [string]::IsNullOrWhiteSpace($PinnedSha256[$AssetName])) {
        $expected = $PinnedSha256[$AssetName].Trim().ToLowerInvariant()
    }

    if (-not [string]::IsNullOrWhiteSpace($expected)) {
        if ($actual -ne $expected) {
            throw "SHA256 mismatch for ${AssetName}: expected $expected, got $actual"
        }
        Write-Host "Verified SHA256 ($AssetName): OK"
    } elseif ($VerifySha256) {
        throw "No pinned or explicit SHA256 provided for $AssetName (-VerifySha256 requires a checksum)."
    } else {
        Write-Warning "No pinned SHA256 recorded for $AssetName; skipping strict check."
    }
}

function Expand-ZipSafely {
    param(
        [string]$ZipPath,
        [string]$DestinationPath
    )
    New-Item -ItemType Directory -Path $DestinationPath -Force | Out-Null
    $destRoot = [System.IO.Path]::GetFullPath($DestinationPath)
    if (-not $destRoot.EndsWith([System.IO.Path]::DirectorySeparatorChar)) {
        $destRootWithSep = $destRoot + [System.IO.Path]::DirectorySeparatorChar
    } else {
        $destRootWithSep = $destRoot
    }

    $archive = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        foreach ($entry in $archive.Entries) {
            $rawName = $entry.FullName
            if ([string]::IsNullOrEmpty($rawName)) {
                continue
            }
            if ([System.IO.Path]::IsPathRooted($rawName)) {
                throw "Unsafe rooted archive entry blocked: $rawName"
            }
            $candidate = [System.IO.Path]::GetFullPath((Join-Path $destRoot $rawName))
            if (-not $candidate.StartsWith($destRootWithSep, [System.StringComparison]::OrdinalIgnoreCase) -and $candidate -ne $destRoot) {
                throw "Zip-Slip path traversal entry blocked: $rawName"
            }
        }
    } finally {
        $archive.Dispose()
    }

    Expand-Archive -LiteralPath $ZipPath -DestinationPath $DestinationPath -Force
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
            Assert-Sha256 -FilePath $zipPath -AssetName $asset -ExpectedSha256 $TypstSha256

            Expand-ZipSafely -ZipPath $zipPath -DestinationPath $extractDir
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
            Assert-Sha256 -FilePath $zipPath -AssetName $asset -ExpectedSha256 $PandocSha256

            Expand-ZipSafely -ZipPath $zipPath -DestinationPath $extractDir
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
