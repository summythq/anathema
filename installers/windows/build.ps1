# Builds the Windows installer: Bridge (Rust) + App (WinUI 3), zipped to <OutDir>\AnathemaInstaller-win-x64.zip.
# Usage: powershell -File build.ps1 [-SingleFile] [-Dotnet path\to\dotnet.exe] [-OutDir dist]
param([switch]$SingleFile, [string]$Dotnet = "dotnet", [string]$OutDir = "dist")
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$dist = Join-Path $root $OutDir
$stage = Join-Path $dist "Anathema"
$version = ([xml](Get-Content (Join-Path $root "App\AnathemaInstaller.csproj"))).Project.PropertyGroup.Version | Where-Object { $_ } | Select-Object -First 1

Remove-Item $dist -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null

Write-Host "== Bridge"
Push-Location (Join-Path $root "Bridge")
cargo build --release --target x86_64-pc-windows-msvc
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
Pop-Location

Write-Host "== App"
$args = @("publish", (Join-Path $root "App\AnathemaInstaller.csproj"), "-c", "Release", "-r", "win-x64", "-p:Platform=x64", "-o", $stage)
if ($SingleFile) { $args += @("-p:PublishSingleFile=true", "-p:IncludeNativeLibrariesForSelfExtract=true", "-p:IncludeAllContentForSelfExtract=true") }
& $Dotnet @args
if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed" }

Copy-Item (Join-Path $root "Bridge\target\x86_64-pc-windows-msvc\release\anathema-bridge.exe") (Join-Path $stage "bridge.exe") -Force
# The pinned Linux bundle the bridge hands to WSL is not tracked in git. Ship it when it is present.
$bundle = Join-Path $root "App\anathema-beta1-linux-x86_64.tar.gz"
# Its SHA-256 is pinned in Bridge\src\wsl.rs (const SHA). Build a new bundle, then update that constant.
if (Test-Path $bundle) {
    $pinned = ([regex]::Match((Get-Content (Join-Path $root "Bridge\src\wsl.rs") -Raw), 'const SHA: &str = "([0-9a-f]{64})"')).Groups[1].Value
    $actual = (Get-FileHash $bundle -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $pinned) { throw "Linux bundle sha256 $actual does not match the SHA pinned in wsl.rs ($pinned)" }
    Copy-Item $bundle $stage -Force
} else { Write-Warning "Linux bundle not found: place anathema-beta1-linux-x86_64.tar.gz in App\ (building the stick will say a part is missing)." }
@{ installer = $version; core = "unknown"; assets = "unknown" } | ConvertTo-Json | Set-Content (Join-Path $stage "bundle.json") -Encoding ascii
Get-ChildItem $stage -Filter *.pdb | Remove-Item -Force

$zip = Join-Path $dist "AnathemaInstaller-win-x64.zip"
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Write-Host "== Done: $zip ($([math]::Round((Get-Item $zip).Length / 1MB, 1)) MB)"
Write-Host "sha256 $hash"
