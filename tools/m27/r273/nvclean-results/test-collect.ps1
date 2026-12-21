# Run under Windows PowerShell 5.1. Only the original helper is read from Program Files.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
. "$PSScriptRoot\Patch-Stick.ps1"
$live = Join-Path $env:ProgramFiles 'AnathemaStick\Stick.ps1'
if (Test-Path -LiteralPath "$live.before-nvclean") { $live = "$live.before-nvclean" }
$source = Read-StickSource $live
$id = [guid]::NewGuid()
$patched = New-StickSource $source $id
[void][scriptblock]::Create([IO.File]::ReadAllText("$PSScriptRoot\Install.ps1"))
if ($patched -notmatch "\[guid\]\x27([0-9a-f-]{36})\x27" -or [guid]$Matches[1] -ne $id) {
    throw 'Partition check missing'
}

# Exercise the generated collect guard before using -TestFolder, which skips it.
function Test-PartitionCheck {
    $Action = 'collect'
    $start = $patched.IndexOf('function Get-SanDiskVolume')
    $selector = $patched.Substring($start, $patched.IndexOf('function Assert-Stable') - $start)
    . ([scriptblock]::Create($selector))
    $digest = [regex]::Match($selector, '[A-F0-9]{64}').Value
    function Get-Sha { $digest }
    function Get-Disk {
        [pscustomobject]@{
            Number=7; BusType='USB'; FriendlyName='SanDisk Cruzer Blade'; Size=8004304896
            IsBoot=$false; IsSystem=$false; IsOffline=$false; IsReadOnly=$false
            NumberOfPartitions=1; SerialNumber='fixture'
        }
    }
    function Get-Partition {
        [pscustomobject]@{
            Size=1608515584; Offset=1048576; GptType='{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
            IsBoot=$false; IsSystem=$false; Guid=$candidate; AccessPaths=@('\\?\Volume{fixture}\')
        }
    }
    $candidate = $id
    if ((Get-SanDiskVolume) -ne '\\?\Volume{fixture}\') { throw 'Expected the fixture volume' }
    $candidate = [guid]::NewGuid()
    try { Get-SanDiskVolume; throw 'Accepted a changed GUID' }
    catch { if ($_.Exception.Message -ne 'USB partition changed') { throw } }
    Write-Host 'Matching partition accepted. Changed partition rejected.'
}
Test-PartitionCheck

$base = Join-Path ([IO.Path]::GetTempPath()) ("nvclean-test-" + [guid]::NewGuid())
$usb = Join-Path $base 'test USB'
$logs = Join-Path $usb 'anathema'
$results = Join-Path $logs 'nvclean-results'
$boot = Join-Path $usb 'EFI\BOOT'
$scriptPath = Join-Path $base 'Stick.ps1'
try {
    [void][IO.Directory]::CreateDirectory($boot)
    [void][IO.Directory]::CreateDirectory($logs)
    Write-NvcleanSetup "$usb\" $id
    $daemon = [IO.File]::ReadAllText("$logs\nvclean-setup\anathema-nvclean.sh")
    $expected = $id.ToString('D').ToUpperInvariant()
    if (!$daemon.Contains("uuid='$expected'") -or $daemon.Contains("`r")) { throw 'Bad staged daemon' }
    [xml]$plist = [IO.File]::ReadAllText("$logs\nvclean-setup\com.anathema.nvclean-results.plist")
    if ($plist.SelectSingleNode('/plist/dict/array/string[2]').InnerText -ne '/Library/PrivilegedHelperTools/anathema-nvclean.sh') {
        throw 'Incorrect launch path'
    }
    Write-Host 'Staged daemon has the fixture GUID, LF endings and matching plist.'
    # Substitute hashes of fixture files, leaving the original Assert-Stable intact.
    foreach ($fixture in @(@($boot,'M27BOOT.EFI','loader'), @($logs,'xargs.txt','allArgs'))) {
        $path = Join-Path $fixture[0] $fixture[1]
        [IO.File]::WriteAllText($path, $fixture[1])
        $hash = (Get-FileHash -LiteralPath $path).Hash
        $patched = $patched -replace ("\$" + $fixture[2] + "='[A-F0-9]{64}'"), ('$' + $fixture[2] + "='$hash'")
    }
    [IO.File]::WriteAllText($scriptPath, $patched)
    [IO.File]::WriteAllText("$logs\boot.log", 'legacy')
    function Invoke-TestCollect($case) {
        $homePath = Join-Path $base $case
        & powershell.exe -NoProfile -File $scriptPath -Action collect -TestFolder $usb -Home75 $homePath
        if ($LASTEXITCODE -ne 0) { throw (Get-Content "$homePath\status.txt" -Raw) }
        $out = (Get-ChildItem -Directory "$homePath\results").FullName
        if ([IO.File]::ReadAllText("$out\boot.log") -ne 'legacy') { throw 'Missing legacy log' }
        $out
    }
    $first = Invoke-TestCollect 'before'
    if (Test-Path "$first\nvclean-results") { throw 'Unexpected results' }
    $stamp = '20261220T010203Z'
    $files = 'nvclean.history','nvclean.state','nvclean.prev.state','uname.txt','sw_vers.txt','summary.txt'
    foreach ($folder in $stamp, ".$stamp.partial", 'other') {
        [void][IO.Directory]::CreateDirectory("$results\$folder")
        foreach ($file in $files + 'unexpected.txt') {
            [IO.File]::WriteAllText("$results\$folder\$file", $file)
        }
    }
    $out = Invoke-TestCollect 'after'
    foreach ($file in $files) {
        if ([IO.File]::ReadAllText("$out\nvclean-results\$stamp\$file") -ne $file) { throw "Bad $file" }
    }
    if (@(Get-ChildItem "$out\nvclean-results" -Recurse -File -Force).Count -ne 6) { throw 'Unexpected file copied' }
    Write-Host 'Legacy collection and six-file snapshot passed. Partial and unknown files ignored.'
} finally {
    if ((Split-Path -Parent $base) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        (Split-Path -Leaf $base) -match '^nvclean-test-[a-f0-9-]{36}$' -and (Test-Path -LiteralPath $base)) {
        Remove-Item -LiteralPath $base -Recurse -Force
    }
}
