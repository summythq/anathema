[CmdletBinding()]
param(
    [string]$Bundle,
    [string]$NativeBundle,
    [string]$Dotnet = 'dotnet',
    [switch]$Test,
    [switch]$Live
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Invoke-CheckedTool([string]$Program, [string[]]$Arguments) {
    # Windows PowerShell turns a native tool's stderr into a terminating error when output is
    # redirected. Judge tools by their exit code only.
    $ErrorActionPreference = 'Continue'
    & $Program @Arguments 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE." }
}

function Copy-BuildInput([string]$Source, [string]$Destination) {
    if ([IO.Path]::GetFullPath($Source) -ne [IO.Path]::GetFullPath($Destination)) {
        Copy-Item -LiteralPath $Source -Destination $Destination -Force
    }
}

$root = $PSScriptRoot
$app = Join-Path $root 'App'
$dist = Join-Path $root 'dist'
$archive = Join-Path $app 'anathema-beta1-linux-x86_64.tar.gz'
$nativeArchive = Join-Path $app 'anathema-beta1-windows-x86_64.tar.gz'
if (!$NativeBundle -and (Test-Path -LiteralPath $nativeArchive -PathType Leaf)) { $NativeBundle = $nativeArchive }
if (!$Bundle -and (Test-Path -LiteralPath $archive -PathType Leaf)) { $Bundle = $archive }
# The Windows bundle runs the core directly and is always required: a package without it would only work through WSL,
# and that must never ship by accident. The Linux bundle only adds the opt-in WSL path (ANATHEMA_WSL=1).
if (!$NativeBundle) { throw 'Provide the pinned Windows archive using -NativeBundle. The Linux archive (-Bundle) only adds the opt-in WSL path.' }
$utf8 = [Text.UTF8Encoding]::new($false)
$inputs = @()
if ($Bundle) {
    if (!(Test-Path -LiteralPath $Bundle -PathType Leaf)) { throw 'The Linux archive given with -Bundle does not exist.' }
    $Bundle = (Resolve-Path -LiteralPath $Bundle).Path
    $rust = [IO.File]::ReadAllText((Join-Path $root 'Bridge\src\wsl.rs'))
    $expected = [regex]::Match($rust, 'const SHA: &str = "([0-9a-f]{64})"').Groups[1].Value
    if (!$expected -or $expected -ne (Get-FileHash -LiteralPath $Bundle -Algorithm SHA256).Hash) {
        throw 'The Linux archive does not match the SHA-256 pinned in wsl.rs.'
    }
    Copy-BuildInput $Bundle $archive
    $inputs += $archive
}
if ($NativeBundle) {
    if (!(Test-Path -LiteralPath $NativeBundle -PathType Leaf)) { throw 'The Windows archive given with -NativeBundle does not exist.' }
    $NativeBundle = (Resolve-Path -LiteralPath $NativeBundle).Path
    $rust = [IO.File]::ReadAllText((Join-Path $root 'Bridge\src\native.rs'))
    $expected = [regex]::Match($rust, 'NATIVE_SHA: &str = "([0-9a-f]{64})"').Groups[1].Value
    if (!$expected -or $expected -ne (Get-FileHash -LiteralPath $NativeBundle -Algorithm SHA256).Hash) {
        throw 'The Windows archive does not match the SHA-256 pinned in native.rs.'
    }
    Copy-BuildInput $NativeBundle $nativeArchive
    $inputs += $nativeArchive
}

Push-Location -LiteralPath $root
try {
    $manifest = @('--locked', '--manifest-path', 'Bridge\Cargo.toml')
    if ($Test -or $Live) {
        Invoke-CheckedTool 'cargo' (@('fmt', '--manifest-path', 'Bridge\Cargo.toml', '--', '--check'))
        Invoke-CheckedTool 'cargo' (@('clippy','--all-targets') + $manifest + @('--','-D','warnings'))
        $flags = @('test') + $manifest
        if ($Live) { $flags += @('--', '--include-ignored', '--test-threads=1') }
        Invoke-CheckedTool 'cargo' $flags
    }
    $target = Join-Path $root 'Bridge\target'
    Invoke-CheckedTool 'cargo' (@('build','--release','--target-dir',$target) + $manifest)
    $helper = Join-Path $app 'anathema-bridge.exe'
    Copy-BuildInput (Join-Path $target 'release\anathema-bridge.exe') $helper
    if ($Test -or $Live) {
        $checks = Join-Path $root 'Tests\bin\Release\checks'
        Invoke-CheckedTool $Dotnet @('build','Tests\Checks.csproj','-c','Release','-o',$checks)
        Copy-Item -LiteralPath (@($inputs) + $helper) -Destination $checks -Force
        $flags = @((Join-Path $checks 'Checks.dll'))
        if ($Live) { $flags += '--live' }
        Invoke-CheckedTool $Dotnet $flags
    }

    $stage = Join-Path $dist ('publish-' + [Guid]::NewGuid().ToString('N'))
    Invoke-CheckedTool $Dotnet @('publish','App\Anathema.csproj','-c','Release','-r','win-x64','-o',$stage,
        '-p:DebugType=None','-p:DebugSymbols=false')
    $file = Join-Path $stage 'Anathema.exe'
    if (!(Test-Path -LiteralPath $file -PathType Leaf) -or @(Get-ChildItem -LiteralPath $stage -Recurse -File).Count -ne 1) {
        throw 'Unexpected publish output. Expected one self-contained Anathema.exe.'
    }
    $mode = if ($Live) { '--self-test-wsl' } else { '--self-test' }
    $process = Start-Process -FilePath $file -ArgumentList $mode -PassThru -Wait -WindowStyle Hidden
    if ($process.ExitCode -ne 0) { throw "Packaged self-test failed with exit code $($process.ExitCode)." }

    $result = Join-Path $dist 'Anathema.exe'
    if (Test-Path -LiteralPath $result -PathType Leaf) {
        $previous = Join-Path $stage 'previous.exe'
        # A virus scan of the fresh EXE can hold it for a moment.
        for ($try = 1; ; $try++) {
            try { [IO.File]::Replace($file, $result, $previous); break }
            catch [IO.IOException] { if ($try -ge 20) { throw }; Start-Sleep -Milliseconds 500 }
        }
        Remove-Item -LiteralPath $previous
    } else {
        [IO.File]::Move($file, $result)
    }
    [IO.Directory]::Delete($stage, $false)
    $hash = (Get-FileHash -LiteralPath $result -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$result.sha256","$hash  Anathema.exe" + [char]10, $utf8)
    Write-Host "Verified $result"
    Write-Host "SHA-256 $hash"
} finally { Pop-Location }
