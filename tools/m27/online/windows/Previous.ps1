# A matching APFS partition and matching boot arguments are both required. A
# separate USB can supply evidence but is never a destination for these moves.
function Assert-AnathemaBootFile([string]$Path, [long]$MaxSize = [long]::MaxValue) {
    $file = [IO.FileInfo]::new($Path)
    if (!$file.Exists -or $file.Length -le 0 -or $file.Length -gt $MaxSize -or
        ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Missing, unexpected or redirected boot file $($file.Name)"
    }
}

function Get-PreviousArguments([string]$Path, [string]$Uuid) {
    Assert-AnathemaBootFile $Path 64KB
    $data = [IO.File]::ReadAllBytes($Path)
    $tokens = [Text.Encoding]::UTF8.GetString($data).Trim() -split '\s+'
    $roots = @($tokens | Where-Object { $_ -like 'rd=*' })
    $ids = @($tokens | Where-Object { $_ -like 'boot-uuid=*' })
    if ($roots.Count -ne 1 -or $roots[0] -cne 'rd=uuid' -or
        $ids.Count -ne 1 -or $ids[0] -ne "boot-uuid=$Uuid") {
        throw 'Previous boot UUID does not match this installation.'
    }
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($data))
}

function Get-AnathemaBootProof([string]$Esp, [string]$Previous, [string]$PreviousArgs) {
    if (!$Previous) {
        Assert-FreeBootPaths $Esp
        return
    }
    $uuid = $Previous.Split(':')[0]
    if ($PreviousArgs) {
        Assert-FreeBootPaths $Esp
        return Get-PreviousArguments $PreviousArgs $uuid
    }
    $support = [IO.Path]::Combine($Esp, 'anathema')
    $efi = [IO.Path]::Combine($Esp, 'EFI\Anathema')
    foreach ($directory in $support,([IO.Path]::Combine($Esp, 'EFI')),$efi) {
        $dir = [IO.DirectoryInfo]::new($directory)
        if (!$dir.Exists -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Missing previous Anathema boot directories. For a separate USB, provide -PreviousArgs.'
        }
    }
    if ([IO.Directory]::GetFileSystemEntries($efi).Length -ne 1) { throw 'Unexpected previous EFI loader directory' }
    $loader = [IO.Path]::Combine($efi, 'BOOTX64.EFI')
    Assert-AnathemaBootFile $loader 16MB
    $data = [IO.File]::ReadAllBytes($loader)
    if ($data[0] -ne 77 -or $data[1] -ne 90 -or ![Text.Encoding]::ASCII.GetString($data).Contains('anathema-xboot')) {
        throw 'Unrecognized previous EFI loader.'
    }
    $hashes = @{loader=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($data))}
    $hashes['xargs.txt'] = Get-PreviousArguments ([IO.Path]::Combine($support, 'xargs.txt')) $uuid
    $known = 'xargs.txt','xkernel','xkc.bin','xcp.bin','xcp2.bin','xcp3.bin','xmark.bin','xpatch-amd',
             'xcpu.txt','xargs-tried.txt','xkc-tried.bin','boot.log','boot-try.log','drives.log',
             'early0.log','early1.log','early2.log','kernel-prev.log','update.log','hwdump.txt','report.txt','usbmap.txt'
    foreach ($path in [IO.Directory]::GetFileSystemEntries($support)) {
        $name = [IO.Path]::GetFileName($path).ToLowerInvariant()
        if ($name -eq 'firmware-acpi') {
            $dir = [IO.DirectoryInfo]::new($path)
            if (!$dir.Exists -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Invalid firmware directory'
            }
            foreach ($dump in $dir.GetFileSystemInfos()) {
                if ($dump.Name -notmatch '^(?:(?:dsdt|ssdt-[0-9]+-[a-z0-9_-]{0,8})\.aml|variables\.txt)$') {
                    throw 'Unexpected file in previous firmware directory'
                }
                Assert-AnathemaBootFile $dump.FullName
                $hashes["firmware-acpi/$($dump.Name.ToLowerInvariant())"] = Get-BootFileHash $dump.FullName
            }
            continue
        }
        if ($name -notin $known) { throw "Unexpected previous boot file $name" }
        if ($name -eq 'xargs.txt') { continue }
        Assert-AnathemaBootFile $path
        $hashes[$name] = Get-BootFileHash $path
    }
    if (!$hashes.ContainsKey('xkernel') -or !$hashes.ContainsKey('xkc.bin')) {
        throw 'Missing previous kernel or collection.'
    }
    return ($hashes.Keys | Sort-Object | ForEach-Object { "$_=$($hashes[$_])" }) -join ' '
}

function Assert-AnathemaBootProof($Plan) {
    $proof = Get-AnathemaBootProof $Plan.Esp $Plan.Previous $Plan.PreviousArgs
    if ($proof -cne $Plan.BootProof) { throw 'Previous boot files changed.' }
}

function Publish-AnathemaBootFiles([string]$Temporary, $Plan) {
    Assert-AnathemaBootProof $Plan
    $esp = $Plan.Esp
    $moves = [Collections.Stack]::new()
    try {
        if ($Plan.Previous -and !$Plan.PreviousArgs) {
            $backup = [IO.Path]::Combine($esp, "anathema-previous-$([guid]::NewGuid())")
            [void][IO.Directory]::CreateDirectory([IO.Path]::Combine($backup,'EFI'))
            Write-Host "Saving previous boot files under $backup"
            foreach ($name in 'EFI\Anathema','anathema') {
                $src = [IO.Path]::Combine($esp, $name)
                $dst = [IO.Path]::Combine($backup, $name)
                [IO.Directory]::Move($src, $dst)
                $moves.Push(@($dst,$src))
            }
        }
        # Directory.Move refuses replacements. Publish the new loader last.
        foreach ($name in 'anathema','EFI\Anathema') {
            $src = [IO.Path]::Combine($Temporary, $name)
            $dst = [IO.Path]::Combine($esp, $name)
            [IO.Directory]::Move($src, $dst)
            $moves.Push(@($dst,$src))
        }
    } catch {
        while ($moves.Count) {
            $from,$to = $moves.Pop()
            [IO.Directory]::Move($from, $to)
        }
        throw
    }
}
