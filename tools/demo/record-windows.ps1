# Record the Windows desktop to lossless video, controllable over SSH.
#
#   record-windows.ps1 start  NAME    record into E:\anathema-demos\NAME\raw.mkv
#   record-windows.ps1 mark   NAME "welcome screen"   add a line to cuts.txt
#   record-windows.ps1 stop   NAME    finish raw.mkv and encode demo.mp4 (1080p H.264)
#
# An SSH session cannot see the desktop, so `start` runs `capture` as a scheduled task
# in the signed-in user's session. Nothing is installed; ffmpeg must already be on PATH.
param(
    [Parameter(Mandatory)][ValidateSet('start', 'capture', 'mark', 'stop')][string]$Action,
    [Parameter(Mandatory)][ValidatePattern('^[\w-]+$')][string]$Name,
    [string]$Text,
    [string]$Root = 'E:\anathema-demos',
    [int]$Output = 0
)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $Root $Name
$task = "anathema-demo-$Name"
$stopFile = Join-Path $dir 'stop'
$startFile = Join-Path $dir 'started'

switch ($Action) {
    'start' {
        New-Item -ItemType Directory -Force $dir | Out-Null
        Remove-Item $stopFile, $startFile -ErrorAction SilentlyContinue
        $run = "powershell -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$PSCommandPath`" capture $Name -Root `"$Root`" -Output $Output"
        schtasks /create /f /tn $task /tr $run /sc once /st 00:00 /it | Out-Null
        schtasks /run /tn $task | Out-Null
        foreach ($i in 1..50) { if (Test-Path $startFile) { break }; Start-Sleep -Milliseconds 200 }
        if (-not (Test-Path $startFile)) { throw 'capture did not start; see ffmpeg.log' }
        "recording to $dir"
    }
    'capture' {
        $info = New-Object Diagnostics.ProcessStartInfo
        $info.FileName = (Get-Command ffmpeg).Source
        $info.Arguments = "-hide_banner -loglevel warning -y -f lavfi -i ddagrab=output_idx=${Output}:framerate=30 " +
            "-vf hwdownload,format=bgra -c:v libx264rgb -preset ultrafast -qp 0 `"$dir\raw.mkv`""
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardInput = $true
        $info.RedirectStandardError = $true
        $ffmpeg = [Diagnostics.Process]::Start($info)
        $errors = $ffmpeg.StandardError.ReadToEndAsync()
        Set-Content $startFile (Get-Date -Format o)
        while (-not (Test-Path $stopFile) -and -not $ffmpeg.HasExited) { Start-Sleep -Milliseconds 200 }
        if (-not $ffmpeg.HasExited) { $ffmpeg.StandardInput.Write('q'); $ffmpeg.StandardInput.Close() }
        $ffmpeg.WaitForExit()
        Set-Content "$dir\ffmpeg.log" $errors.Result
    }
    'mark' {
        $since = (Get-Date) - [datetime](Get-Content $startFile)
        Add-Content "$dir\cuts.txt" ('{0:hh\:mm\:ss}  {1}' -f $since, $Text)
    }
    'stop' {
        Set-Content $stopFile 'stop'
        foreach ($i in 1..100) { if (Test-Path "$dir\ffmpeg.log") { break }; Start-Sleep -Milliseconds 200 }
        schtasks /delete /f /tn $task | Out-Null
        ffmpeg -hide_banner -loglevel error -y -i "$dir\raw.mkv" -vf "scale=1920:1080:force_original_aspect_ratio=decrease:flags=lanczos,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,format=yuv420p" -c:v libx264 -preset medium -crf 17 -movflags +faststart "$dir\demo.mp4"
        "$dir\demo.mp4"
    }
}
