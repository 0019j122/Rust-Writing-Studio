@echo off
setlocal
cd /d "%~dp0"
if not exist "%~dp0logs" mkdir "%~dp0logs"
cargo run -- web 127.0.0.1:3000 >> "%~dp0logs\studio-startup.log" 2>&1
if errorlevel 1 (
    echo.
    echo The Rust Writing Studio server stopped with an error.
    echo See logs\studio-startup.log for details.
)
