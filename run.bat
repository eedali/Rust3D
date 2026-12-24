@echo off
rem Rust3D: opens the window. The program is built first when it is missing or older than the last commit.
rem "run.bat scene.r3d" opens a file, "run.bat build" builds in any case.
setlocal
cd /d "%~dp0"
set "EXE=target\release\r3d.exe"
set "STAMP=target\release\built-from.txt"
set "HEAD=none"
for /f "delims=" %%h in ('git rev-parse HEAD 2^>nul') do set "HEAD=%%h"
set "BUILT="
if exist "%STAMP%" set /p BUILT=<"%STAMP%"
set "FILE=%~1"
if defined RUN_DRY goto :dry
if /i "%FILE%"=="build" goto :build
if not exist "%EXE%" goto :build
if "%BUILT%"=="%HEAD%" goto :open
if "%BUILT%"=="" goto :build
rem another commit, but nothing that goes into the program: no need to build
git diff --quiet "%BUILT%" "%HEAD%" -- apps crates Cargo.toml Cargo.lock .cargo rust-toolchain.toml 2>nul
if errorlevel 1 goto :build
>"%STAMP%" echo %HEAD%
:open
if /i "%FILE%"=="build" set "FILE="
set "R3D_WINDOW=1"
if "%FILE%"=="" goto :empty
start "" /b "%EXE%" "%FILE%"
exit /b 0
:empty
start "" /b "%EXE%"
exit /b 0
:build
if not exist "oidn\OpenImageDenoise.dll" python tools\fetch_oidn.py
echo Building Rust3D. The first time takes several minutes.
cargo build --release -p r3d
if errorlevel 1 goto :fail
>"%STAMP%" echo %HEAD%
goto :open
:fail
echo.
echo The build failed (see above). If a Rust3D window is open, close it and start this file again.
pause
exit /b 1
:dry
set "NEED=yes"
if exist "%EXE%" if not "%BUILT%"=="" git diff --quiet "%BUILT%" "%HEAD%" -- apps crates Cargo.toml Cargo.lock .cargo rust-toolchain.toml 2>nul && set "NEED=no"
echo DRY: "%EXE%" "%FILE%" in "%CD%" built from [%BUILT%], now at [%HEAD%], build needed: %NEED%
exit /b 0
