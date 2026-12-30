@echo off
setlocal
cd /d "%~dp0" || exit /b 1
if not exist ".\serial24.exe" if exist "..\Cargo.toml" if exist "..\src\main.rs" cd ..
if not exist ".\serial24.exe" exit /b 1
start "" ".\serial24.exe" --software
