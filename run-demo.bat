@echo off
setlocal
cd /d "%~dp0"
if not exist "%~dp0logs" mkdir "%~dp0logs"
echo Starting Rust Writing Studio in DEMO mode...
echo Sample workspace will be created in .demo-studio (your studio-data is untouched).
echo The browser will open automatically at http://127.0.0.1:3000 when the server is ready.
echo.
cargo run -- demo 127.0.0.1:3000 >> "%~dp0logs\studio-startup.log" 2>&1
if errorlevel 1 (
    echo.
    echo The Rust Writing Studio demo stopped with an error.
    echo See logs\studio-startup.log for details.
    pause
)
