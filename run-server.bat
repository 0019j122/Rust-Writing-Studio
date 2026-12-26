@echo off
setlocal
cd /d "%~dp0"
if not exist "%~dp0logs" mkdir "%~dp0logs"
echo Starting Rust Writing Studio...
echo The browser will open automatically at http://127.0.0.1:3000 when the server is ready.
echo (If this is the first run, it may take a while to compile.)
echo.
cargo run -- web 127.0.0.1:3000 >> "%~dp0logs\studio-startup.log" 2>&1
if errorlevel 1 (
    echo.
    echo The Rust Writing Studio server stopped with an error.
    echo See logs\studio-startup.log for details.
    pause
)
