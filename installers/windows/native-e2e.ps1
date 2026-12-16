# Times a full build through anathema-bridge.exe, natively and (with -Wsl) through WSL 2, on the same PC and inputs.
# Writes no USB drive: it stops at %LOCALAPPDATA%\Anathema\out\stick.img.
#
#   .\native-e2e.ps1 -Dir <folder with anathema-bridge.exe and the bundle(s)> -PasswordFile <file> [-Wsl] [-Clean]
#
# -Clean deletes the native work folder first, so the build starts from extraction (the download cache is kept).
# Each step's events go to e2e-<mode>-<step>.log next to this script; the summary goes to e2e-<mode>.txt.
param(
    [Parameter(Mandatory)] [string]$Dir,
    [Parameter(Mandatory)] [string]$PasswordFile,
    [string]$User = 'Tester',
    [switch]$Wsl,
    [switch]$Clean
)
$ErrorActionPreference = 'Stop'
$bridge = Join-Path $Dir 'anathema-bridge.exe'
if (-not (Test-Path $bridge)) { throw "No anathema-bridge.exe in $Dir" }
$mode = if ($Wsl) { 'wsl' } else { 'native' }
if ($Wsl) { $env:ANATHEMA_WSL = '1' } else { Remove-Item Env:ANATHEMA_WSL -ErrorAction SilentlyContinue }
$data = Join-Path $env:LOCALAPPDATA 'Anathema'
if ($Clean -and -not $Wsl) { Remove-Item -Recurse -Force (Join-Path $data 'work') -ErrorAction SilentlyContinue }
Remove-Item (Join-Path $data 'out\stick.img') -ErrorAction SilentlyContinue
$session = [guid]::NewGuid().ToString('N')
$summary = Join-Path $PSScriptRoot "e2e-$mode.txt"
$ram = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
"mode $mode, $([Environment]::ProcessorCount) logical cores, $ram GB RAM, $(Get-Date -Format o)" | Set-Content $summary

function Step([string]$name, [string[]]$arguments, [string]$stdin = $null) {
    $log = Join-Path $PSScriptRoot "e2e-$mode-$name.log"
    $psi = [Diagnostics.ProcessStartInfo]::new($bridge)
    # Windows PowerShell 5.1 has no ArgumentList; every argument here is a word, a hex id or an account name
    $psi.Arguments = $arguments -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $p = [Diagnostics.Process]::Start($psi)
    if ($stdin) { $p.StandardInput.WriteLine($stdin) }
    $p.StandardInput.Close()
    $err = $p.StandardError.ReadToEndAsync()
    $lines = [Collections.Generic.List[string]]::new()
    $w = [IO.StreamWriter]::new($log)
    while ($null -ne ($line = $p.StandardOutput.ReadLine())) {
        $lines.Add($line)
        $w.WriteLine("$([int]$watch.Elapsed.TotalSeconds)s $line")
        $w.Flush()
    }
    $w.Close()
    $p.WaitForExit()
    $watch.Stop()
    $text = "{0,-8} exit {1,3}  {2,8:N1} min" -f $name, $p.ExitCode, $watch.Elapsed.TotalMinutes
    Add-Content $summary $text
    Write-Host $text
    if ($err.Result) { Add-Content $log "stderr: $($err.Result)" }
    return @{ Code = $p.ExitCode; Lines = $lines }
}

$probe = Step 'probe' @('probe')
Add-Content $summary ($probe.Lines | Where-Object { $_ -like '*"probe"*' })
$license = Step 'license' @('license', $session)
$digest = ($license.Lines | ForEach-Object { [regex]::Match($_, '"sha256":"([0-9a-f]{64})"') } | Where-Object Success | Select-Object -Last 1).Groups[1].Value
if (-not $digest) { throw 'The license step showed no terms digest.' }
$fetch = Step 'fetch' @('fetch', $session, $digest)
if ($fetch.Code -ne 0) { throw 'fetch failed' }
$password = (Get-Content -Raw $PasswordFile).TrimEnd("`r", "`n")
$build = Step 'build' @('build', $session, $User) $password
# the core's own step events with their elapsed seconds, for a per-step comparison of the two modes
Add-Content $summary (Get-Content (Join-Path $PSScriptRoot "e2e-$mode-build.log") | Where-Object { $_ -match '"event":"step"' })
if ($build.Code -ne 0) { throw 'build failed' }
$img = Get-Item (Join-Path $data 'out\stick.img')
Add-Content $summary ("image {0} bytes, sha256 {1}" -f $img.Length, (Get-FileHash $img -Algorithm SHA256).Hash.ToLower())
Get-Content $summary
