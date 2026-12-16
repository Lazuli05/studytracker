param(
    [switch]$Quiet,
    [switch]$KeepData
)

$ErrorActionPreference = "SilentlyContinue"

$InstallDir = Join-Path $env:LOCALAPPDATA "StudyPulse"
$StartMenuLnk = Join-Path ([Environment]::GetFolderPath("Programs")) "StudyPulse.lnk"
$DesktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "StudyPulse.lnk"
$RegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\StudyPulse"

# Stop running StudyPulse if active
Get-Process -Name "StudyPulse" | Stop-Process -Force
Start-Sleep -Milliseconds 300

# Remove shortcuts and Installed Apps registry entry
if (Test-Path $StartMenuLnk) { Remove-Item -Path $StartMenuLnk -Force }
if (Test-Path $DesktopLnk) { Remove-Item -Path $DesktopLnk -Force }
if (Test-Path $RegPath) { Remove-Item -Path $RegPath -Recurse -Force }

if (Test-Path $InstallDir) {
    if ($KeepData) {
        Get-ChildItem -Path $InstallDir -Exclude "data" | Remove-Item -Recurse -Force
    } else {
        # Schedule removal cleanly in case this script itself is running from inside $InstallDir
        Start-Process -FilePath "cmd.exe" -ArgumentList "/c ping 127.0.0.1 -n 2 >nul & rmdir /s /q `"$InstallDir`"" -WindowStyle Hidden
    }
}

if (-not $Quiet) {
    Write-Host "StudyPulse has been uninstalled." -ForegroundColor Yellow
}
