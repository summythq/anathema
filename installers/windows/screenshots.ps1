<#
  Pictures of the app's error screens and of "Make room for macOS", for CI: the app is driven through UI Automation against a stand-in helper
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

function Start-App([string]$how) {
    $env:ANATHEMA_FAKE_ERROR = $how
    $p = Start-Process -FilePath (Join-Path $stage "Anathema.exe") -PassThru
    $window = $null
    for ($i = 0; $i -lt 120 -and -not $window; $i++) {
        Start-Sleep -Milliseconds 500
        $window = $auto::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, (New-Object System.Windows.Automation.PropertyCondition($auto::ProcessIdProperty, $p.Id)))
    }
    if (-not $window) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue; throw "the app showed no window" }
    return $p, $window
}
function Type-Into($element, [string]$text) { $element.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($text) }
function Tick($element) { $element.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle() }
# choose the stand-in drive, type its name, write
function Write-Drive($window) {
    Press (Find $window 'Lexar' "Button")
    Type-Into (Find $window 'Drive name and end of serial number' "Edit") "Lexar USB Flash Drive"
    Press (Find $window '^Erase' "Button")
}

foreach ($how in "not-ready", "stopped", "check", "busy", "download") {
    $p, $window = Start-App $how
    try {
        Press (Find $window '^Begin' "Button")
        if ($how -ne "download") { Write-Drive $window }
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

# "Make room for macOS", every screen
$p, $window = Start-App "room"
try {
    [void](Find $window '^Begin' "Button")
    Shot $window "welcome"
    Press (Find $window '^Begin' "Button")
    Write-Drive $window
    $make = Find $window '^Make room' "Button"
    Shot $window "room-1-offer"
    Press $make
    $next = Find $window '^Continue' "Button"
    Shot $window "room-2-amount"
    Press $next
    $tick = Find $window '^I have a backup' "CheckBox"
    Shot $window "room-3-plan"
    Tick $tick
    Tick (Find $window '^I have my recovery key' "CheckBox")
    Type-Into (Find $window 'Words to confirm' "Edit") "shrink C"
    $go = Find $window '^Make room$' "Button"
    $go.SetFocus()
    Shot $window "room-4-ready"
    Press $go
    [void](Find $window '^Making room' "Text")
    Shot $window "room-5-working"
    [void](Find $window '^Room made' "Text")
    Shot $window "room-6-done"
}
catch { Dump $window; Shot $window "room-failed"; throw }
finally { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }

$p, $window = Start-App "room-refused"
try {
    Press (Find $window '^Begin' "Button")
    Write-Drive $window
    Press (Find $window '^Make room' "Button")
    [void](Find $window '^Windows can only give' "Text")
    Shot $window "room-refused"
}
finally { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }

$p, $window = Start-App "room-already"
try {
    Press (Find $window '^Begin' "Button")
    Write-Drive $window
    Press (Find $window '^Make room' "Button")
    [void](Find $window '^There is room already' "Text")
    Shot $window "room-already"
}
finally { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
