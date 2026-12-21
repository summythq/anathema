# Run as a normal Windows user. With no size, only preview the Apple catalog.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Image,
    [Parameter(Mandatory)][ValidatePattern('^[A-Fa-f0-9]{64}$')][string]$Sha256,
    [ValidatePattern('^[1-9][0-9]*$')][string]$SizeMiB,
    [string]$Distro = 'Debian',
    [ValidateRange(1, 64)][int]$Jobs = 2,
    [ValidatePattern('^[1-9][0-9]*$')][string]$SizeBytes
)
$ErrorActionPreference = 'Stop'
if ($SizeMiB -and $SizeBytes) { throw 'Supply only one partition size.' }
if ($SizeMiB) { $SizeBytes = [string]([long]$SizeMiB * 1MB) }
if ($SizeBytes -and ([long]$SizeBytes -lt 40GB -or [long]$SizeBytes -gt 512GB -or [long]$SizeBytes % 4096)) {
    throw 'Expected 40 to 512 GiB in whole 4096-byte blocks.'
}
function ConvertTo-LinuxFile([string]$File) {
    $resolved = (Get-Item -LiteralPath $File).FullName
    $path = wsl.exe -d $Distro --exec wslpath -a -u $resolved
    if ($LASTEXITCODE -ne 0 -or !$path) { throw "Could not map $resolved into $Distro" }
    return $path
}
$scriptPath = ConvertTo-LinuxFile (Join-Path $PSScriptRoot '..\stage.py')
$source = ConvertTo-LinuxFile $Image
$options = @('--windows-path', '--jobs', $Jobs)
if ($SizeBytes) { $options += @('--size-bytes', $SizeBytes) }
wsl.exe -d $Distro --exec python3 -B $scriptPath $source $Sha256 @options
if ($LASTEXITCODE -ne 0) { throw "WSL staging stopped ($LASTEXITCODE)" }
