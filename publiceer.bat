@echo off
setlocal
cd /d "%~dp0"

for /f "tokens=2 delims== " %%V in ('findstr /b /c:"version = " Cargo.toml') do set VERSION=%%~V
set VERSION=%VERSION:"=%
set TARGET=dist\CdR-Toolkit-%VERSION%.exe
if not exist "%TARGET%" set TARGET=dist\CdR-Toolkit.exe

if not exist "%TARGET%" (
  echo Geen release-executable gevonden. Voer eerst build_exe.bat uit.
  exit /b 1
)

powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0check_release.ps1" -File "%TARGET%"
if errorlevel 1 exit /b 1
for /f "tokens=*" %%H in ('certutil -hashfile "%TARGET%" SHA256 ^| findstr /v /c:"hash of file" /c:"CertUtil"') do set SHA=%%H

>"dist\version.txt" echo %VERSION%
>>"dist\version.txt" echo %SHA%
echo Aangemaakt: dist\version.txt
echo Bron: %TARGET%
echo Versie: %VERSION%
echo SHA256: %SHA%
exit /b 0
