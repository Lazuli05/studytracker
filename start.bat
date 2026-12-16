@echo off
setlocal
cd /d "%~dp0"

if exist "target\release\StudyPulse.exe" (
    start "" /b "target\release\StudyPulse.exe" %*
    exit /b 0
)

echo Building StudyPulse (release binary)...
cargo build --release
if errorlevel 1 (
    echo Build failed. Make sure Rust/Cargo is installed.
    pause
    exit /b 1
)

start "" /b "target\release\StudyPulse.exe" %*
