param(
    [switch]$NoDesktopShortcut
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$SourceExe = Join-Path $ScriptDir "target\release\StudyPulse.exe"
$SourceIco = Join-Path $ScriptDir "assets\studypulse.ico"
$SourceUninstall = Join-Path $ScriptDir "uninstall.ps1"

if (-not (Test-Path $SourceExe)) {
    Write-Host "[StudyPulse] Release binary not found, building with cargo..."
    Push-Location $ScriptDir
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    } finally {
        Pop-Location
    }
}

$InstallDir = Join-Path $env:LOCALAPPDATA "StudyPulse"
$InstalledExe = Join-Path $InstallDir "StudyPulse.exe"
$InstalledIco = Join-Path $InstallDir "studypulse.ico"
$InstalledUninstall = Join-Path $InstallDir "uninstall.ps1"

# Stop running installed instance if active
Get-Process -Name "StudyPulse" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 250

New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
Copy-Item -Path $SourceExe -Destination $InstalledExe -Force
if (Test-Path $SourceIco) {
    Copy-Item -Path $SourceIco -Destination $InstalledIco -Force
}
if (Test-Path $SourceUninstall) {
    Copy-Item -Path $SourceUninstall -Destination $InstalledUninstall -Force
}

$WshShell = New-Object -ComObject WScript.Shell

# Start Menu shortcut (makes "StudyPulse" appear in Windows Start & Search)
$StartMenuPrograms = [Environment]::GetFolderPath("Programs")
$StartMenuLnk = Join-Path $StartMenuPrograms "StudyPulse.lnk"
$sc1 = $WshShell.CreateShortcut($StartMenuLnk)
$sc1.TargetPath = $InstalledExe
$sc1.WorkingDirectory = $InstallDir
$sc1.Description = "StudyPulse — Local Engineering Study Tracker"
if (Test-Path $InstalledIco) { $sc1.IconLocation = "$InstalledIco,0" }
$sc1.Save()

# Desktop shortcut
$DesktopLnk = $null
if (-not $NoDesktopShortcut) {
    $DesktopDir = [Environment]::GetFolderPath("Desktop")
    $DesktopLnk = Join-Path $DesktopDir "StudyPulse.lnk"
    $sc2 = $WshShell.CreateShortcut($DesktopLnk)
    $sc2.TargetPath = $InstalledExe
    $sc2.WorkingDirectory = $InstallDir
    $sc2.Description = "StudyPulse — Local Engineering Study Tracker"
    if (Test-Path $InstalledIco) { $sc2.IconLocation = "$InstalledIco,0" }
    $sc2.Save()
}

# Register in Windows Settings -> Apps -> Installed apps (per-user HKCU, no admin required)
$RegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\StudyPulse"
New-Item -Path $RegPath -Force | Out-Null
$SizeKB = [int][Math]::Ceiling(((Get-Item $InstalledExe).Length) / 1KB)

Set-ItemProperty -Path $RegPath -Name "DisplayName" -Value "StudyPulse"
Set-ItemProperty -Path $RegPath -Name "DisplayVersion" -Value "2.0.0"
Set-ItemProperty -Path $RegPath -Name "Publisher" -Value "StudyPulse (Local)"
Set-ItemProperty -Path $RegPath -Name "InstallLocation" -Value $InstallDir
Set-ItemProperty -Path $RegPath -Name "DisplayIcon" -Value $(if (Test-Path $InstalledIco) { $InstalledIco } else { $InstalledExe })
Set-ItemProperty -Path $RegPath -Name "UninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$InstalledUninstall`""
Set-ItemProperty -Path $RegPath -Name "QuietUninstallString" -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$InstalledUninstall`" -Quiet"
Set-ItemProperty -Path $RegPath -Name "EstimatedSize" -Value $SizeKB -Type DWord
Set-ItemProperty -Path $RegPath -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $RegPath -Name "NoRepair" -Value 1 -Type DWord
Set-ItemProperty -Path $RegPath -Name "InstallDate" -Value (Get-Date -Format "yyyyMMdd")

# Tell Windows Explorer / Start Menu to immediately refresh cached app icons
try {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class ShellIconRefresh {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int eventId, int flags, IntPtr item1, IntPtr item2);
}
"@ -ErrorAction SilentlyContinue
    [ShellIconRefresh]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)
} catch {}

Write-Host ""
Write-Host "StudyPulse installed successfully!" -ForegroundColor Green
Write-Host "  App binary : $InstalledExe"
Write-Host "  Start Menu : $StartMenuLnk"
if ($DesktopLnk) { Write-Host "  Desktop    : $DesktopLnk" }
Write-Host "  Uninstall  : Windows Settings -> Apps -> Installed apps -> StudyPulse"
