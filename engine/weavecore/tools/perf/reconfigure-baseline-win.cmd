@echo off
setlocal EnableExtensions
rem Configure the Windows game and runtime test builds for a baseline, then build the game target.
rem Environment overrides: REPO_ROOT, GAME_SOURCE_DIR, GAME_BUILD_DIR (or WEAVECORE_BUILD_DIR),
rem RUNTIME_SOURCE_DIR, RUNTIME_BUILD_DIR, LOG_DIR, CMAKE, VCVARS64, JOBS, GAME_TARGET,
rem CMAKE_CONFIGURE_ARGS, RUNTIME_CONFIGURE_ARGS.

if not defined REPO_ROOT for %%I in ("%~dp0..\..\..\..") do set "REPO_ROOT=%%~fI"
if not defined GAME_SOURCE_DIR set "GAME_SOURCE_DIR=%REPO_ROOT%\engine\weavecore\game-build\weavecore"
if not defined GAME_BUILD_DIR if defined WEAVECORE_BUILD_DIR set "GAME_BUILD_DIR=%WEAVECORE_BUILD_DIR%"
if not defined GAME_BUILD_DIR set "GAME_BUILD_DIR=%REPO_ROOT%\build\baseline\weavecore"
if not defined RUNTIME_SOURCE_DIR set "RUNTIME_SOURCE_DIR=%REPO_ROOT%\engine\weavecore\runtime"
if not defined RUNTIME_BUILD_DIR set "RUNTIME_BUILD_DIR=%REPO_ROOT%\build\baseline\runtime"
if not defined LOG_DIR set "LOG_DIR=%REPO_ROOT%\work\bench\logs"
if not defined JOBS set "JOBS=8"
if not defined GAME_TARGET set "GAME_TARGET=weavecore"
if not defined RUNTIME_CONFIGURE_ARGS set "RUNTIME_CONFIGURE_ARGS=%CMAKE_CONFIGURE_ARGS%"

if not defined VCVARS64 if exist "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" set "VCVARS64=%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if defined VCVARS64 if exist "%VCVARS64%" call "%VCVARS64%" >nul
if not defined CMAKE for %%C in (cmake.exe) do if not "%%~$PATH:C"=="" set "CMAKE=%%~$PATH:C"
if not defined CMAKE if exist "%ProgramFiles%\CMake\bin\cmake.exe" set "CMAKE=%ProgramFiles%\CMake\bin\cmake.exe"
if not defined CMAKE if exist "C:\Program Files\CMake\bin\cmake.exe" set "CMAKE=C:\Program Files\CMake\bin\cmake.exe"
if not defined CMAKE set "CMAKE=cmake"

if not exist "%GAME_SOURCE_DIR%\CMakeLists.txt" (
  echo error: game CMake source not found: %GAME_SOURCE_DIR%
  echo Set GAME_SOURCE_DIR to the game-build CMake source directory.
  exit /b 2
)
if not exist "%RUNTIME_SOURCE_DIR%\CMakeLists.txt" (
  echo error: runtime CMake source not found: %RUNTIME_SOURCE_DIR%
  echo Set RUNTIME_SOURCE_DIR to the runtime CMake source directory.
  exit /b 2
)
if not exist "%GAME_BUILD_DIR%" mkdir "%GAME_BUILD_DIR%"
if not exist "%RUNTIME_BUILD_DIR%" mkdir "%RUNTIME_BUILD_DIR%"
if not exist "%LOG_DIR%" mkdir "%LOG_DIR%"

echo === configuring %GAME_BUILD_DIR% from %GAME_SOURCE_DIR% ===
"%CMAKE%" -S "%GAME_SOURCE_DIR%" -B "%GAME_BUILD_DIR%" %CMAKE_CONFIGURE_ARGS% > "%LOG_DIR%\baseline-game-configure.log" 2>&1
set "CONFIGURE_EXIT=%ERRORLEVEL%"
echo GAME_CONFIGURE_EXIT=%CONFIGURE_EXIT%
if not "%CONFIGURE_EXIT%"=="0" exit /b %CONFIGURE_EXIT%

echo === configuring runtime tests in %RUNTIME_BUILD_DIR% from %RUNTIME_SOURCE_DIR% ===
"%CMAKE%" -S "%RUNTIME_SOURCE_DIR%" -B "%RUNTIME_BUILD_DIR%" %RUNTIME_CONFIGURE_ARGS% > "%LOG_DIR%\baseline-runtime-configure.log" 2>&1
set "RUNTIME_CONFIGURE_EXIT=%ERRORLEVEL%"
echo RUNTIME_CONFIGURE_EXIT=%RUNTIME_CONFIGURE_EXIT%
if not "%RUNTIME_CONFIGURE_EXIT%"=="0" exit /b %RUNTIME_CONFIGURE_EXIT%

echo === building %GAME_TARGET% (current tree) ===
"%CMAKE%" --build "%GAME_BUILD_DIR%" --target %GAME_TARGET% -j %JOBS% > "%LOG_DIR%\baseline-game-build.log" 2>&1
set "BUILD_EXIT=%ERRORLEVEL%"
echo GAME_BUILD_EXIT=%BUILD_EXIT%
exit /b %BUILD_EXIT%
