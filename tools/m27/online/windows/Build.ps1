# Run as a normal Windows user. With no size, only preview the Apple catalog.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Image,
    [Parameter(Mandatory)][ValidatePattern('^[A-Fa-f0-9]{64}$')][string]$Sha256,
    [ValidateRange(40960, 524288)][int]$SizeMiB,
    [string]$Distro = 'Debian',
    [ValidateRange(1, 64)][int]$Jobs = 2
)
$ErrorActionPreference = 'Stop'
function ConvertTo-LinuxFile([string]$File) {
    $resolved = (Get-Item -LiteralPath $File).FullName
    $path = wsl.exe -d $Distro --exec wslpath -a -u $resolved
    if ($LASTEXITCODE -ne 0 -or !$path) { throw "Could not map $resolved into $Distro" }
    return $path
}
$scriptPath = ConvertTo-LinuxFile (Join-Path $PSScriptRoot '..\stage.py')
$source = ConvertTo-LinuxFile $Image
$options = @('--windows-path', '--jobs', $Jobs)
if ($PSBoundParameters.ContainsKey('SizeMiB')) { $options += @('--size-mib', $SizeMiB) }
wsl.exe -d $Distro --exec python3 -B $scriptPath $source $Sha256 @options
if ($LASTEXITCODE -ne 0) { throw "WSL staging stopped ($LASTEXITCODE)" }
