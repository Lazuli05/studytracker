@echo off
rem Builds dist\StudyTracker.exe (a single file, no console window).
cd /d "%~dp0"
py -3 -m pip install -r requirements.txt pyinstaller || exit /b 1
py -3 -m PyInstaller --noconfirm --clean --onefile --windowed --name StudyTracker ^
  --icon assets\icon.ico --add-data "assets\fonts;assets\fonts" --exclude-module tkinter app.py || exit /b 1
echo.
echo Built dist\StudyTracker.exe
