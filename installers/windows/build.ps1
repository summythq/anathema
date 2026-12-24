<#
.SYNOPSIS
  Builds the Anathema USB installer for Windows (x64) and zips it.

.EXAMPLE
  .\build.ps1 -Flash ..\..\target\release\anathema-flash.exe -Out dist -Version 0.1.2

  The output folder gets Anathema-windows-x64-VERSION.zip, and the unpacked app in Anathema-windows-x64-VERSION\.
  This script never runs cargo: build anathema-flash.exe yourself and pass its path.
#>
param(
    [Parameter(Mandatory = $true)][string]$Flash,
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Version = "0.1.2"
)

$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path

if (-not (Test-Path -LiteralPath $Flash -PathType Leaf)) {
    throw "anathema-flash.exe not found: $Flash"
}
if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Version must look like 1.2.3, got: $Version"
}

New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Out = (Resolve-Path -LiteralPath $Out).Path
$name = "Anathema-windows-x64-$Version"
$stage = Join-Path $Out $name
$zip = Join-Path $Out "$name.zip"

if (Test-Path -LiteralPath $stage) { Remove-Item -Recurse -Force -LiteralPath $stage }
if (Test-Path -LiteralPath $zip) { Remove-Item -Force -LiteralPath $zip }

$project = Join-Path $here "App\Anathema.App.csproj"
& dotnet publish $project -c Release -r win-x64 --self-contained true `
    -p:WindowsPackageType=None -p:PublishSingleFile=false -p:Version=$Version `
    -o $stage
if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed with exit code $LASTEXITCODE" }

# the helper goes next to Anathema.exe
Copy-Item -LiteralPath $Flash -Destination (Join-Path $stage "anathema-flash.exe") -Force

# licences
$license = Join-Path $here "..\..\LICENSE"
if (-not (Test-Path -LiteralPath $license)) { throw "LICENSE not found at $license" }
Copy-Item -LiteralPath $license -Destination (Join-Path $stage "LICENSE") -Force
Copy-Item -LiteralPath (Join-Path $here "THIRD_PARTY.txt") -Destination (Join-Path $stage "THIRD_PARTY.txt") -Force
Copy-Item -LiteralPath (Join-Path $here "..\..\THIRD_PARTY_CRATES.txt") -Destination (Join-Path $stage "THIRD_PARTY_CRATES.txt") -Force

foreach ($f in @("Anathema.exe", "anathema-flash.exe", "LICENSE", "THIRD_PARTY.txt", "THIRD_PARTY_CRATES.txt")) {
    if (-not (Test-Path -LiteralPath (Join-Path $stage $f))) { throw "missing from the package: $f" }
}

# zip (Compress-Archive exists in PowerShell 5.1)
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal
Write-Host "Wrote $zip"
