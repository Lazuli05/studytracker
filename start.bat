@echo off
cd /d "%~dp0"
where py >nul 2>nul && (py -3 tracker.py %*) || (python tracker.py %*)
pause
