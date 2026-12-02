# Drive the installed WebView through Windows' accessibility API, as a screen reader does.
param([Parameter(Mandatory)][int]$AppProcessId)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$app = Get-Process -Id $AppProcessId
$app.Refresh()
if ($app.MainWindowHandle -eq 0) { throw 'RecallOS has no main window' }
$window = [Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
function Find-Control([string]$name) {
    $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $name)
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
    $control = Find-Control $name
    $pattern = $control.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
    $pattern.Invoke()
}
Invoke-Control 'Sample workspace'
$null = Find-Control 'Hub address'
Invoke-Control 'Sample workspace'
Invoke-Control 'Tree'
$null = Find-Control 'Module 6 practical report'
Invoke-Control 'Chat'
Invoke-Control 'merge Mod 6 Prac Report into Module 6 practical report'
Invoke-Control 'Apply edit'
Invoke-Control 'Undo'
$null = Find-Control 'Undone'
Write-Host 'Installed app passed native pairing form, Tree navigation and Chat preview, apply and undo.'
