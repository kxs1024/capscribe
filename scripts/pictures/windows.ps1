# Saves sections of the settings window as pictures with their numbers for names.
# Called by make.py, which has started the program.
param([int]$Process, [string]$Folder, [int[]]$Sections)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Native {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32")] public static extern bool SetProcessDPIAware();
    [DllImport("user32")] public static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32")] public static extern bool PrintWindow(IntPtr window, IntPtr context, uint flags);
}
'@
[void][Native]::SetProcessDPIAware()
$automation = [Windows.Automation.AutomationElement]

$byProcess = New-Object Windows.Automation.PropertyCondition($automation::ProcessIdProperty, $Process)
$tab = New-Object Windows.Automation.PropertyCondition($automation::ControlTypeProperty, [Windows.Automation.ControlType]::TabItem)
$tabs = @()
foreach ($try in 1..100) {
    foreach ($window in $automation::RootElement.FindAll('Children', $byProcess)) {
        $tabs = @($window.FindAll('Descendants', $tab))
        if ($tabs.Count) { break }
    }
    if ($tabs.Count) { break }
    Start-Sleep -Milliseconds 100
}
if (!$tabs.Count) { throw 'The settings window has not opened.' }
Start-Sleep -Milliseconds 1000
$handle = [IntPtr]$window.Current.NativeWindowHandle
foreach ($section in $Sections) {
    $tabs[$section].GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Start-Sleep -Milliseconds 500
    $rect = New-Object Native+Rect
    [void][Native]::GetClientRect($handle, [ref]$rect)
    $picture = New-Object Drawing.Bitmap($rect.Right, $rect.Bottom)
    $graphics = [Drawing.Graphics]::FromImage($picture)
    $context = $graphics.GetHdc()
    [void][Native]::PrintWindow($handle, $context, 3) # PW_CLIENTONLY | PW_RENDERFULLCONTENT
    $graphics.ReleaseHdc($context)
    $picture.Save((Join-Path $Folder "$section.png"))
}
