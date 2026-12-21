#Requires -Version 5.1
#Requires -RunAsAdministrator
param([switch]$Undo)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
. "$PSScriptRoot\Patch-Stick.ps1"

$live = Join-Path $env:ProgramFiles 'AnathemaStick\Stick.ps1'
$backup = "$live.before-nvclean"
$previous = [IO.File]::Exists($backup)
if ($previous) { $source = Read-StickSource $backup }
else { $source = Read-StickSource $live }

if ($Undo) {
    if (!$previous) { throw 'No saved Stick.ps1' }
    # Keep any later admin edits intact.
    $current = [IO.File]::ReadAllText($live)
    if ($current -notmatch "\[guid\]\x27([0-9a-f-]{36})\x27") { throw 'Unknown installed version' }
    if ($current -cne (New-StickSource $source $Matches[1])) { throw 'Stick.ps1 has changed' }
    [IO.File]::Replace($backup, $live, "$live.removed")
    Write-Host 'Original collect restored. USB files and past results retained.'
    return
}

$stick = Get-StickTarget $source
$id = ([guid]$stick.Guid).ToString('D').ToUpperInvariant()
$updated = New-StickSource $source $id
if ($previous -and [IO.File]::ReadAllText($live) -cne $updated) {
    throw 'Stick.ps1 or the target partition changed. No update made.'
}
Write-NvcleanSetup $stick.Root $id

if (!$previous) {
    [IO.File]::WriteAllText("$live.new", $updated)
    [IO.File]::Replace("$live.new", $live, $backup)
}
Write-Host 'Updated collect and staged macOS files. Keep this USB partition UUID for setup:'
Write-Host $id
