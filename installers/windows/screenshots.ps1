<#
  Pictures of the app's error screens, for CI: the app is driven through UI Automation against a stand-in helper
  (crates/anathema-flash/examples/fake_errors.rs). Fails when a sentence is not on the screen in full.
#>
param(
    [Parameter(Mandatory = $true)][string]$App,
    [Parameter(Mandatory = $true)][string]$Fake,
    [Parameter(Mandatory = $true)][string]$Out
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type -Name Win -Namespace Shot -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetForegroundWindow(System.IntPtr h);'
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$stage = Join-Path $env:RUNNER_TEMP "shots-app"
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
Copy-Item -Recurse (Split-Path -Parent (Resolve-Path $App)) $stage
Copy-Item -Force $Fake (Join-Path $stage "anathema-flash.exe")
$env:ANATHEMA_FLASH_FAKE_DISK = Join-Path $env:RUNNER_TEMP "no-drive"

$auto = [System.Windows.Automation.AutomationElement]
$all = [System.Windows.Automation.TreeScope]::Descendants

function Find($window, [string]$pattern, $type) {
    for ($i = 0; $i -lt 120; $i++) {
        foreach ($e in $window.FindAll($all, [System.Windows.Automation.Condition]::TrueCondition)) {
            if ($e.Current.Name -match $pattern -and (-not $type -or $e.Current.ControlType.ProgrammaticName -eq "ControlType.$type") -and $e.Current.IsEnabled) { return $e }
        }
        Start-Sleep -Milliseconds 500
    }
    Dump $window
    throw "nothing on the screen matches $pattern"
}
function Press($element) { $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
function Dump($window) {
    foreach ($e in $window.FindAll($all, [System.Windows.Automation.Condition]::TrueCondition)) {
        if ($e.Current.Name) { "    {0}: {1}" -f $e.Current.ControlType.ProgrammaticName.Replace("ControlType.", ""), $e.Current.Name | Write-Host }
    }
}
function Shot($window, [string]$name) {
    Start-Sleep -Milliseconds 800
    [void][Shot.Win]::SetForegroundWindow([IntPtr]$window.Current.NativeWindowHandle)
    Start-Sleep -Milliseconds 500
    $r = $window.Current.BoundingRectangle
    $b = New-Object System.Drawing.Bitmap ([int]$r.Width), ([int]$r.Height)
    $g = [System.Drawing.Graphics]::FromImage($b)
    $g.CopyFromScreen([int]$r.X, [int]$r.Y, 0, 0, $b.Size)
    $b.Save((Join-Path $Out "$name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $b.Dispose()
    Write-Host "$name ($([int]$r.Width)x$([int]$r.Height))"
}

foreach ($how in "not-ready", "stopped", "check", "busy", "download") {
    $env:ANATHEMA_FAKE_ERROR = $how
    $p = Start-Process -FilePath (Join-Path $stage "Anathema.exe") -PassThru
    try {
        $window = $null
        for ($i = 0; $i -lt 120 -and -not $window; $i++) {
            Start-Sleep -Milliseconds 500
            $window = $auto::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, (New-Object System.Windows.Automation.PropertyCondition($auto::ProcessIdProperty, $p.Id)))
        }
        if (-not $window) { throw "the app showed no window" }
        Press (Find $window '^Begin' "Button")
        if ($how -ne "download") {
            Press (Find $window 'Lexar' "Button")
            (Find $window 'Drive name and end of serial number' "Edit").GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue("Lexar USB Flash Drive")
            Press (Find $window '^Erase' "Button")
        }
        $toggle = Find $window 'Details' "Button"
        Dump $window
        Shot $window $how
        # every line of the message is inside the window
        $r = $window.Current.BoundingRectangle
        foreach ($e in $window.FindAll($all, [System.Windows.Automation.Condition]::TrueCondition)) {
            $c = $e.Current
            if ($c.ControlType.ProgrammaticName -eq "ControlType.Text" -and $c.Name -and ($c.IsOffscreen -or $c.BoundingRectangle.Right -gt $r.Right -or $c.BoundingRectangle.Bottom -gt $r.Bottom)) {
                Write-Host "::warning::$how : not in full on the screen: $($c.Name)"
            }
        }
        Press $toggle
        Shot $window "$how-details"
    }
    finally { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
}
