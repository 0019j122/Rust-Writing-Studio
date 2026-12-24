@echo off
setlocal
cd /d "%~dp0"
title Rust Writing Studio Launcher

set "LOG_DIR=%~dp0logs"
set "LOG_FILE=%LOG_DIR%\studio-startup.log"
if not exist "%LOG_DIR%" mkdir "%LOG_DIR%"

where cargo >nul 2>nul
if errorlevel 1 (
    echo Rust Cargo was not found.
    echo Install Rust from https://rustup.rs/ and try again.
    echo.
    pause
    exit /b 1
)

echo Starting Rust Writing Studio...
echo Startup output is saved to:
echo %LOG_FILE%
echo.

start "Rust Writing Studio Server" /min "%~dp0run-server.bat"

echo Waiting for the first build and web server to finish...
powershell -NoProfile -ExecutionPolicy Bypass -Command "$deadline=(Get-Date).AddMinutes(15); $ready=$false; while ((Get-Date) -lt $deadline) { try { $response=Invoke-WebRequest -UseBasicParsing -Uri 'http://127.0.0.1:3000/' -TimeoutSec 2; if ($response.StatusCode -eq 200) { $ready=$true; break } } catch {}; Start-Sleep -Seconds 2 }; if ($ready) { exit 0 } else { exit 1 }"
if errorlevel 1 (
    echo.
    echo The studio did not start. Details from the startup log:
    echo --------------------------------------------------------
    if exist "%LOG_FILE%" type "%LOG_FILE%"
    echo --------------------------------------------------------
    echo If this is the first run, install Rust, CMake, LLVM/Clang, and
    echo the Visual Studio C++ Build Tools, then run this file again.
    echo.
    pause
    exit /b 1
)

start "" "http://127.0.0.1:3000"
echo.
echo The studio is open in your browser.
echo Keep the minimized "Rust Writing Studio Server" window running.
echo Startup log: %LOG_FILE%
echo Press any key to close this launcher. The server window stays running.
pause >nul
