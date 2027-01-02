@echo off
setlocal EnableExtensions
rem Build the current Windows game executable and runtime test binaries for a baseline.
rem Environment overrides: REPO_ROOT, GAME_BUILD_DIR (or WEAVECORE_BUILD_DIR), RUNTIME_BUILD_DIR,
rem LOG_DIR, CMAKE, VCVARS64, JOBS, GAME_TARGET, RUNTIME_TARGETS.

if not defined REPO_ROOT for %%I in ("%~dp0..\..\..\..") do set "REPO_ROOT=%%~fI"
if not defined GAME_BUILD_DIR if defined WEAVECORE_BUILD_DIR set "GAME_BUILD_DIR=%WEAVECORE_BUILD_DIR%"
if not defined GAME_BUILD_DIR set "GAME_BUILD_DIR=%REPO_ROOT%\build\baseline\weavecore"
if not defined RUNTIME_BUILD_DIR set "RUNTIME_BUILD_DIR=%REPO_ROOT%\build\baseline\runtime"
if not defined LOG_DIR set "LOG_DIR=%REPO_ROOT%\work\bench\logs"
if not defined JOBS set "JOBS=8"
if not defined GAME_TARGET set "GAME_TARGET=weavecore"
if not defined RUNTIME_TARGETS set "RUNTIME_TARGETS=nxrt_tests nxrt_gfx_tests"

if not defined VCVARS64 if exist "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" set "VCVARS64=%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if defined VCVARS64 if exist "%VCVARS64%" call "%VCVARS64%" >nul
if not defined CMAKE for %%C in (cmake.exe) do if not "%%~$PATH:C"=="" set "CMAKE=%%~$PATH:C"
if not defined CMAKE if exist "%ProgramFiles%\CMake\bin\cmake.exe" set "CMAKE=%ProgramFiles%\CMake\bin\cmake.exe"
if not defined CMAKE if exist "C:\Program Files\CMake\bin\cmake.exe" set "CMAKE=C:\Program Files\CMake\bin\cmake.exe"
if not defined CMAKE set "CMAKE=cmake"

if not exist "%GAME_BUILD_DIR%\CMakeCache.txt" (
  echo error: game build directory is not configured: %GAME_BUILD_DIR%
  echo Run reconfigure-baseline-win.cmd first or set GAME_BUILD_DIR.
  exit /b 2
)
if not exist "%RUNTIME_BUILD_DIR%\CMakeCache.txt" (
  echo error: runtime test build directory is not configured: %RUNTIME_BUILD_DIR%
  echo Set RUNTIME_BUILD_DIR to a configured runtime build directory.
  exit /b 2
)
if not exist "%LOG_DIR%" mkdir "%LOG_DIR%"

set "RESULT=0"
echo === building %GAME_TARGET% (current tree) ===
"%CMAKE%" --build "%GAME_BUILD_DIR%" --target %GAME_TARGET% -j %JOBS% > "%LOG_DIR%\baseline-game-build.log" 2>&1
set "GAME_EXIT=%ERRORLEVEL%"
echo GAME_BUILD_EXIT=%GAME_EXIT%
if not "%GAME_EXIT%"=="0" set "RESULT=%GAME_EXIT%"

echo === building runtime tests (current tree) ===
"%CMAKE%" --build "%RUNTIME_BUILD_DIR%" --target %RUNTIME_TARGETS% -j %JOBS% > "%LOG_DIR%\baseline-runtime-build.log" 2>&1
set "RUNTIME_EXIT=%ERRORLEVEL%"
echo RUNTIME_BUILD_EXIT=%RUNTIME_EXIT%
if not "%RUNTIME_EXIT%"=="0" if "%RESULT%"=="0" set "RESULT=%RUNTIME_EXIT%"
exit /b %RESULT%
