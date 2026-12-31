@echo off
setlocal
cd /d "%~dp0"

echo [1/3] Rust release-build maken...
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0build_release.ps1"
if errorlevel 1 goto :fout

echo [2/3] Uitvoer samenstellen...
if not exist "dist" mkdir "dist"
for /f "tokens=2 delims== " %%V in ('findstr /b /c:"version = " Cargo.toml') do set VERSION=%%~V
set VERSION=%VERSION:"=%
if not defined CARGO_TARGET_DIR set "CARGO_TARGET_DIR=target"
copy /Y "%CARGO_TARGET_DIR%\release\cdr-toolkit.exe" "dist\CdR-Toolkit-%VERSION%.exe" >nul
if errorlevel 1 goto :fout
copy /Y "README.md" "dist\README.md" >nul
copy /Y "resources\FFMPEG-NOTICE.md" "dist\FFMPEG-NOTICE.md" >nul
if errorlevel 1 goto :fout
copy /Y "dist\CdR-Toolkit-%VERSION%.exe" "dist\CdR-Toolkit.exe" >nul
if errorlevel 1 (
  echo.
  echo dist\CdR-Toolkit.exe is waarschijnlijk nog geopend.
  echo De nieuwe build staat wel klaar als dist\CdR-Toolkit-%VERSION%.exe
  echo Sluit de oude app en voer de kopieerstap opnieuw uit indien nodig.
)

echo [3/3] Klaar: dist\CdR-Toolkit-%VERSION%.exe
echo.
echo FFmpeg is in de executable ingebouwd; geen aparte installatie nodig.
pause
exit /b 0

:fout
echo Build mislukt.
pause
exit /b 1
