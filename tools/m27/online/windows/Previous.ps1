# A matching APFS partition and matching boot arguments are both required. A
# separate USB can supply evidence but is never a destination for these moves.
function Assert-AnathemaBootFile([string]$Path, [long]$MaxSize = [long]::MaxValue, [switch]$AllowEmpty) {
    $file = [IO.FileInfo]::new($Path)
    if (!$file.Exists -or (!$AllowEmpty -and $file.Length -le 0) -or $file.Length -gt $MaxSize -or
        ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Missing, unexpected or redirected boot file $($file.Name)"
    }
}

function Get-PreviousArguments([string]$Path, [string]$Uuid) {
    Assert-AnathemaBootFile $Path 64KB
    $data = [IO.File]::ReadAllBytes($Path)
    $text = [Text.UTF8Encoding]::new($false,$true).GetString($data)
    $text = $text -creplace '(?<!\S)boot-uuid="([0-9a-fA-F-]{36})"(?=\s|$)', 'boot-uuid=$1'
    if (!(Test-AnathemaBootArguments $text $Uuid)) {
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
    $hashes = @{}
    foreach ($loader in [IO.Directory]::GetFileSystemEntries($efi)) {
        $name = [IO.Path]::GetFileName($loader).ToLowerInvariant()
        if ($name -in 'menu.efi','.contentvisibility') {
            if ($name -eq 'menu.efi') { Assert-MenuProgram $loader }
            else {
                Assert-AnathemaBootFile $loader 8
                if ([IO.File]::ReadAllText($loader) -cne 'Disabled') { throw 'Invalid menu visibility' }
            }
            $hashes[$name] = Get-BootFileHash $loader
            continue
        }
        if ($name -notin 'bootx64.efi','bootx64.efi.prev','bootx64.efi.new') { throw 'Unexpected previous EFI loader directory' }
        Assert-AnathemaBootFile $loader 16MB
        $data = [IO.File]::ReadAllBytes($loader)
        # update::is_ours looks for the UTF-16 kernel path at any byte alignment.
        $binary = [Text.Encoding]::Latin1.GetString($data)
        $kernel = [Text.Encoding]::Latin1.GetString([Text.Encoding]::Unicode.GetBytes('\anathema\xkernel'))
        if (!$binary.StartsWith('MZ',[StringComparison]::Ordinal) -or !$binary.Contains('anathema-xboot: ') -or
            !$binary.Contains($kernel)) { throw 'Unrecognized previous EFI loader.' }
        $hashes[$name] = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($data))
    }
    if (!$hashes.ContainsKey('bootx64.efi')) { throw 'Missing previous EFI loader.' }
    $switches = 'watchdog','xbootlog','xpoweroff','xhwdump','xpatch-tsc','xpat-wc','xpatch-amd','xpatch-spoof',
                'xamdflat','xreport','xnosmt','xacpiforce','xfwvars','no-usb-map','xnosleep','no-usb-handoff'
    $payloads = $switches + @('xargs.txt','xkernel','xkc.bin','xcp.bin','xcp2.bin','xcp3.bin','xmark.bin',
                'xcpu.txt','xwatchdog','xwatchdog-try','xskip','xstop','xigpu','xgop','xlogo.raw',
                'xargs-try.txt','xkc-try.bin')
    $logs = 'update-pending','update-undo','update-rolled-back','xargs-tried.txt','xkc-tried.bin','boot.log',
            'boot-try.log','drives.log','early0.log','early1.log','early2.log','kernel-prev.log','update.log',
            'hwdump.txt','report.txt','usbmap.txt'
    foreach ($path in [IO.Directory]::GetFileSystemEntries($support)) {
        $name = [IO.Path]::GetFileName($path).ToLowerInvariant()
        if ($name -eq 'start.cfg') {
            $null = Read-StartSettings $path
            $hashes[$name] = Get-BootFileHash $path
            continue
        }
        if ($name -eq 'boot-order-before.txt') {
            Assert-AnathemaBootFile $path 327679
            if ([IO.File]::ReadAllText($path) -cnotmatch '\A[0-9A-F]{4}( [0-9A-F]{4})*\z') { throw 'Invalid saved boot order' }
            $hashes[$name] = Get-BootFileHash $path
            continue
        }
        if ($name -in 'wanted-build.txt','wanted-build.txt.new') {
            Assert-AnathemaBootFile $path 11
            if ([IO.File]::ReadAllText($path) -cnotmatch '\A[0-9]{1,3}[A-Z][0-9]{1,5}[a-z]?\n\z') { throw 'Invalid requested build' }
            $hashes[$name] = Get-BootFileHash $path
            continue
        }
        if ($name -in 'drivers','wanted') {
            $dir = [IO.DirectoryInfo]::new($path)
            if (!$dir.Exists -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid Companion directory' }
            foreach ($item in $dir.GetFileSystemInfos()) {
                $base = $item.Name.ToLowerInvariant() -creplace '\.new\z',''
                if ($name -eq 'drivers') { $base = $item.Name.ToLowerInvariant() -creplace '\.(prev|new)\z','' }
                if ($base -notin 'manifest.json','manifest.json.sig','revoked.json','revoked.json.sig' -and
                    !($name -eq 'drivers' -and $base -cmatch '\A[a-z0-9_-][a-z0-9_.-]{0,54}\.kext\.tar\z')) {
                    throw "Unexpected file in $name"
                }
                Assert-AnathemaBootFile $item.FullName
                $hashes["$name/$($item.Name.ToLowerInvariant())"] = Get-BootFileHash $item.FullName
            }
            continue
        }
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
        $base = $name -replace '\.(prev|new|prev-absent)\z',''
        if ($base -notin $payloads -and $name -notin $logs) { throw "Unexpected previous boot file $name" }
        if ($name.EndsWith('.prev-absent')) {
            Assert-AnathemaBootFile $path 0 -AllowEmpty
        } elseif ($base -in 'xargs.txt','xargs-try.txt') {
            $hashes[$name] = Get-PreviousArguments $path $uuid
            continue
        } else {
            Assert-AnathemaBootFile $path -AllowEmpty:($base -in $switches)
        }
        $hashes[$name] = Get-BootFileHash $path
    }
    if ($hashes.ContainsKey('start.cfg') -ne $hashes.ContainsKey('menu.efi') -or
        $hashes.ContainsKey('start.cfg') -ne $hashes.ContainsKey('.contentvisibility')) { throw 'Incomplete start menu' }
    if (!$hashes.ContainsKey('xargs.txt')) { throw 'Missing previous boot arguments.' }
    if (!$hashes.ContainsKey('xkernel') -or !$hashes.ContainsKey('xkc.bin')) {
        throw 'Missing previous kernel or collection.'
    }
    return ($hashes.Keys | Sort-Object | ForEach-Object { "$_=$($hashes[$_])" }) -join ' '
}

function Assert-AnathemaBootProof($Plan) {
    $proof = Get-AnathemaBootProof $Plan.Esp $Plan.Previous $Plan.PreviousArgs
    if ($proof -cne $Plan.BootProof) { throw 'Previous boot files changed.' }
}

function Sync-AnathemaEsp([string]$Esp) {
    [Anathema.Partition]::FlushEsp([guid]$Esp.Substring(10,38))
}

function Publish-AnathemaBootFiles([string]$Temporary, $Plan) {
    Assert-AnathemaBootProof $Plan
    $esp = $Plan.Esp
    $moves = [Collections.Stack]::new()
    $done = $false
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
                Sync-AnathemaEsp $esp
            }
        }
        # Directory.Move refuses replacements. Publish the new loader last.
        foreach ($name in 'anathema','EFI\Anathema') {
            $src = [IO.Path]::Combine($Temporary, $name)
            $dst = [IO.Path]::Combine($esp, $name)
            [IO.Directory]::Move($src, $dst)
            $moves.Push(@($dst,$src))
            Sync-AnathemaEsp $esp
        }
        $done = $true
    } finally {
        # Not catch: Ctrl+C skips it.
        if (!$done) {
            while ($moves.Count) {
                $from,$to = $moves.Pop()
                [IO.Directory]::Move($from, $to)
            }
            Sync-AnathemaEsp $esp
        }
    }
}
