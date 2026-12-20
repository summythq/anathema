#requires -Version 7.3
param([Parameter(Mandatory)][string]$Fixture)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot\Plan.ps1"
Add-Type -Path "$PSScriptRoot\Partition.cs"

function Expect-Refusal([scriptblock]$Action, [string]$Reason) {
    try { & $Action } catch {
        if ($_.Exception.Message -notlike "*$Reason*") { throw }
        return
    }
    throw "Expected refusal matching $Reason"
}

$disk = @{PartitionStyle='GPT'; BusType='NVMe'; IsOffline=$false; IsReadOnly=$false
          LogicalSectorSize=512; UniqueId='test'; Number=2}
$p = @{DiskNumber=2; IsBoot=$false; IsSystem=$false; IsReadOnly=$false; IsOffline=$false; IsHidden=$false
       DriveLetter='T'; Guid=[guid]::NewGuid(); GptType='{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}'; Size=40GB; Offset=1MB}
$v = @{DriveType='Fixed'; DriveLetter='T'; FileSystem='NTFS'; FileSystemLabel='ANATHEMA';
       HealthStatus='Healthy'; Path='\\?\Volume{e45412f5-8616-46bc-923f-26cedde0927b}\'}
Assert-AnathemaTarget $disk $p $v FullyDecrypted @()
if ([guid]$v.Path.Substring(10,38) -ne [guid]'e45412f5-8616-46bc-923f-26cedde0927b') { throw 'Volume GUID parsing' }
foreach ($flag in 'IsBoot','IsSystem','IsReadOnly','IsHidden','IsOffline') {
    $bad = $p.Clone()
    $bad[$flag] = $true
    Expect-Refusal { Assert-AnathemaTarget $disk $bad $v FullyDecrypted @() } 'dedicated'
}
foreach ($size in (40GB - 1MB), (512GB + 1MB), (40GB + 4096)) {
    $bad = $p.Clone()
    $bad.Size = $size
    Expect-Refusal { Assert-AnathemaTarget $disk $bad $v FullyDecrypted @() } 'dedicated'
}
$bad = $disk.Clone()
$bad.BusType = 'USB'
Expect-Refusal { Assert-AnathemaTarget $bad $p $v FullyDecrypted @() } 'internal GPT'
Expect-Refusal { Assert-AnathemaTarget $disk $p $v FullyEncrypted @() } 'decrypted'
Expect-Refusal { Assert-AnathemaTarget $disk $p $v FullyDecrypted @(@{Name='important.txt'}) } 'contains files'
$extent = [byte[]]::new(32)
[BitConverter]::GetBytes([uint32]1).CopyTo($extent,0)
[BitConverter]::GetBytes([uint32]2).CopyTo($extent,8)
[BitConverter]::GetBytes([long]1MB).CopyTo($extent,16)
[BitConverter]::GetBytes([long]32GB).CopyTo($extent,24)
[Anathema.Partition]::CheckExtent($extent,2,1MB,32GB)
foreach ($index in 0,8,16,24) {
    $wrong = $extent.Clone()
    $wrong[$index]++
    Expect-Refusal { [Anathema.Partition]::CheckExtent($wrong,2,1MB,32GB) } 'no longer matches'
}

$dir = [IO.Directory]::CreateTempSubdirectory('ana-plan-')
try {
    $stage = $dir.FullName
    $Fixture = (Get-Item -LiteralPath $Fixture).FullName
    $image = "$Fixture\apfs.img"
    $uuid = (Get-Content -LiteralPath "$Fixture\volume-uuid" -Raw).Trim()
    $hash = (Get-FileHash -LiteralPath $image).Hash
    $src = [IO.File]::OpenRead($image)
    try {
        [Anathema.Partition]::CheckImage($src,640MB,$uuid,$hash)
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,640MB,[guid]::NewGuid(),$hash) } 'boot UUID'
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,641MB,$uuid,$hash) } 'fit partition'
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,640MB,$uuid,('0'*64)) } 'changed'
    } finally { $src.Dispose() }
    $src = [IO.File]::OpenRead("$Fixture\single.img")
    try {
        Expect-Refusal { [Anathema.Partition]::CheckImage($src,128MB,$uuid,$hash) } 'Preboot'
    } finally { $src.Dispose() }

    $efi = "$stage\windows-esp"
    foreach ($subdir in 'esp\anathema','esp\EFI\BOOT','windows-esp\EFI\Microsoft\Boot','windows-esp\EFI\BOOT') {
        [void][IO.Directory]::CreateDirectory("$stage\$subdir")
    }
    [IO.File]::WriteAllText("$efi\EFI\Microsoft\Boot\bootmgfw.efi", 'windows')
    [IO.File]::WriteAllText("$efi\EFI\BOOT\BOOTX64.EFI", 'fallback')
    [IO.File]::WriteAllText("$stage\esp\EFI\BOOT\BOOTX64.EFI", 'loader')
    foreach ($file in 'xkernel','xkc.bin','xcp.bin','xcp2.bin','xcp3.bin','xmark.bin','xpatch-amd') {
        [IO.File]::WriteAllText("$stage\esp\anathema\$file", 'fixture')
    }
    [IO.File]::WriteAllText("$stage\esp\anathema\xargs.txt", "rd=uuid boot-uuid=$uuid")
    Expect-Refusal { Get-AnathemaFiles $stage 'incorrect' } 'UUID mismatch'
    $files = Get-AnathemaFiles $stage $uuid
    $plan = @{Esp=$efi; Free=100MB}
    Assert-EspSpace $plan $files
    Expect-Refusal { Assert-EspSpace @{Esp=$efi; Free=1MB} $files } 'EFI needs'
    Copy-AnathemaBootFiles $files $efi
    Expect-Refusal { Assert-EspSpace $plan $files } 'Existing'
    if ([IO.File]::ReadAllText("$efi\EFI\Microsoft\Boot\bootmgfw.efi") -ne 'windows' -or
        [IO.File]::ReadAllText("$efi\EFI\BOOT\BOOTX64.EFI") -ne 'fallback' -or
        [IO.File]::ReadAllText("$efi\EFI\Anathema\BOOTX64.EFI") -ne 'loader') {
        throw 'EFI isolation failed'
    }
    'Partition policy, extent, APFS UUID, readback hash and EFI isolation passed.'
} finally {
    $dir.Delete($true)
}
