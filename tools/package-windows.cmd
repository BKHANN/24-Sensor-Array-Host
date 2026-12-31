@echo off
setlocal
cd /d "%~dp0.." || exit /b 1
cargo build --release --locked --bin serial24
if errorlevel 1 exit /b 1
if not exist dist mkdir dist
if not exist dist exit /b 1
set "BASE=Serial24-0.6.1-Windows-x64"
set "NAME=%BASE%"
set /a REV=1 >nul
:check
if not exist "dist\%NAME%" if not exist "dist\%NAME%.zip" goto create
set /a REV+=1 >nul
set "NAME=%BASE%-r%REV%"
goto check
:create
set "OUT=dist\%NAME%"
mkdir "%OUT%" || exit /b 1
mkdir "%OUT%\profiles" || exit /b 1
if not defined CARGO_TARGET_DIR set "CARGO_TARGET_DIR=target"
copy /b "%CARGO_TARGET_DIR%\release\serial24.exe" "%OUT%\serial24.exe" >nul || exit /b 1
copy /b "LICENSE" "%OUT%\LICENSE" >nul || exit /b 1
copy /b "tools\Serial24-guide.md" "%OUT%\README.md" >nul || exit /b 1
copy /b "tools\Demo.cmd" "%OUT%\Demo.cmd" >nul || exit /b 1
copy /b "tools\Software.cmd" "%OUT%\Software.cmd" >nul || exit /b 1
copy /b "profiles\temperature8.json" "%OUT%\profiles\temperature8.json" >nul || exit /b 1
powershell.exe -NoProfile -NonInteractive -Command "$ErrorActionPreference='Stop'; $dir=$env:OUT; if ((Get-Item -LiteralPath ($dir+'\serial24.exe')).VersionInfo.ProductVersion -ne '0.6.1') {throw 'Version mismatch'}; Compress-Archive -LiteralPath $dir -DestinationPath ($dir+'.zip'); (Get-FileHash -Algorithm SHA256 -LiteralPath ($dir+'.zip')).Hash"
if errorlevel 1 exit /b 1
echo Built "%CD%\%OUT%\serial24.exe" and "%CD%\%OUT%.zip"
