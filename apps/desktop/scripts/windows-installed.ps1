# Drive the installed WebView through Windows' accessibility API, as a screen reader does.
param([Parameter(Mandatory)][int]$AppProcessId)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class RecallOSTestMouse {
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
}
"@
$app = Get-Process -Id $AppProcessId
$app.Refresh()
if ($app.MainWindowHandle -eq 0) { throw 'RecallOS has no main window' }
$window = [Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
function Find-Control([string]$name, [switch]$Button) {
    $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $name)
    if ($Button) {
        $condition = [Windows.Automation.AndCondition]::new($condition,
            [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Button))
    }
    $deadline = [datetime]::UtcNow.AddSeconds(25)
    do {
        $control = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
        if ($control) { return $control }
        Start-Sleep -Milliseconds 200
    } while ([datetime]::UtcNow -lt $deadline)
    $children = $window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
    $names = $children | ForEach-Object { $_.Current.Name } | Where-Object { $_ } | Select-Object -First 35
    throw "Missing '$name' in installed window. Visible controls: $($names -join ', ')"
}
function Invoke-Control([string]$name) {
    Write-Host "Clicking '$name'"
    $control = Find-Control $name -Button
    $pattern = $null
    if ($control.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
        $pattern.Invoke()
        return
    }
    # WebView2 toggle buttons can expose Toggle or ExpandCollapse instead of Invoke.
    # A click through the Windows input system takes the same path for all three.
    $point = $control.GetClickablePoint()
    [void][RecallOSTestMouse]::SetCursorPos([int]$point.X, [int]$point.Y)
    [RecallOSTestMouse]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    [RecallOSTestMouse]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 200
}
Invoke-Control 'Sample workspace · Settings'
$null = Find-Control 'Hub address'
Invoke-Control 'Sample workspace · Settings'
Invoke-Control 'Tree'
$null = Find-Control 'Module 6 practical report'
Invoke-Control 'Chat'
Invoke-Control 'merge Mod 6 Prac Report into Module 6 practical report'
Invoke-Control 'Apply edit'
Invoke-Control 'Undo'
$null = Find-Control 'Undone'
Write-Host 'Installed app passed native pairing form, Tree navigation and Chat preview, apply and undo.'
