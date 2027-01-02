@echo off
rem Configure and build the module libraries of one game (games\<id>), sccache kept in work\build\sccache.
rem   scripts\build_game.cmd <id> [extra ninja args, e.g. -j 20 | -k 0 | <id>_sdk]
rem A game folder games\<id> is a CMake project that takes NX_ROOT (the repository root: game\, work\) and has a target <id>_modules.
rem Environment: NX_JOBS (default: logical CPUs minus two, capped at 16) = compile processes;
rem NX_BUILD (default <root>\work\build\<id>). The EmblemWeave launcher always supplies a memory-aware NX_JOBS.
setlocal
if "%~1"=="" (
    echo usage: scripts\build_game.cmd ^<id^> [ninja args]
    exit /b 2
)
rem the game id without quotes, and the arguments after it (cmd's shift does not change %*)
set "GAME=%~1"
set "ARGS=%*"
call set "ARGS=%%ARGS:*%1=%%"
set "HERE=%~dp0"
set "ROOT=%HERE%..\.."
for %%I in ("%ROOT%") do set "ROOT=%%~fI"
if not exist "%HERE%..\games\%GAME%\CMakeLists.txt" (
    echo no game folder games\%GAME%
    exit /b 2
)
set "BUILD_NAME=%GAME%"
if /i "%GAME%"=="fortunesweave" set "BUILD_NAME=weavecore"
if not defined NX_BUILD set "NX_BUILD=%ROOT%\work\build\%BUILD_NAME%"
if not defined NX_JOBS set /a NX_JOBS=%NUMBER_OF_PROCESSORS%-2
if not defined NX_JOBS set "NX_JOBS=1"
if %NX_JOBS% LSS 1 set "NX_JOBS=1"
if %NX_JOBS% GTR 16 set "NX_JOBS=16"
if not defined SCCACHE_DIR set "SCCACHE_DIR=%ROOT%\work\build\sccache"
if not defined SCCACHE_SERVER_PORT set "SCCACHE_SERVER_PORT=24339"
if not defined SCCACHE_CACHE_SIZE set "SCCACHE_CACHE_SIZE=20G"
rem CMAKE_SUPPRESS_REGENERATION: the configure on the next line runs on every build, and Ninja must not
rem re-run it from a timestamp comparison. A release extracted with files newer than the clock, or an
rem output written in the same tick as an input, otherwise loops "Re-running CMake" until Ninja's
rem 100-try limit (issue #34).
rem CMAKE_NINJA_FORCE_RESPONSE_FILE: Ninja otherwise writes object paths into the command line, and
rem cmd.exe splits an unquoted `&` in an absolute source path (for example `PC Ports & Recomps`) into
rem two commands (issue #38). Response files keep every path one argument, including spaces,
rem parentheses, Unicode and long object lists.

rem --- configure fast path --------------------------------------------------------------------------------------
rem The configure below is the whole cost of a build with nothing to do (~9 s of the ~10 s), and on an existing tree it
rem adds no information. configure_stamp.py digests what it actually depends on: the CMake files/toolchain, the compiler,
rem the environment the game folder reads, and every directory nxrecomp_add_module globs with CONFIGURE_DEPENDS (Ninja
rem cannot re-glob for us under CMAKE_SUPPRESS_REGENERATION). A matching stamp skips the configure; NX_FORCE_CONFIGURE=1
rem always configures, and a missing or unreadable stamp configures.
set "NX_STAMP=%NX_BUILD%\.nx-configure-stamp"
set "NX_PY=%ROOT%\tools\.venv\Scripts\python.exe"
set "NX_SKIP_CONFIGURE="
if not defined NX_FORCE_CONFIGURE if exist "%NX_BUILD%\CMakeCache.txt" if exist "%NX_BUILD%\build.ninja" if exist "%NX_PY%" (
    "%NX_PY%" "%HERE%configure_stamp.py" "%GAME%" "%HERE%..\games\%GAME%" "%ROOT%" > "%NX_STAMP%.new" 2>nul
    if not errorlevel 1 if exist "%NX_STAMP%" (
        fc /b "%NX_STAMP%" "%NX_STAMP%.new" >nul 2>&1 && set "NX_SKIP_CONFIGURE=1"
    )
    del "%NX_STAMP%.new" >nul 2>&1
)
rem With the graph known current, a dry run answers "is there anything to do" without the MSVC environment that
rem nx_env.cmd sets up (a compile needs it, an empty DAG does not). Only an exact "no work to do" from Ninja ends the build
rem here; anything else -- work, a reconfigure Ninja wants, a missing ninja.exe -- falls through to the real build. Only for
rem the plain invocation: an extra argument can name another target (scripts\build_game.cmd fortunesweave fortunesweave_sdk), which a dry run
rem of fortunesweave_modules would not see. With arguments the build always runs; only the configure is skipped.
if defined NX_SKIP_CONFIGURE if "%ARGS%"=="" if exist "%ROOT%\tools\bin\ninja.exe" (
    "%ROOT%\tools\bin\ninja.exe" -C "%NX_BUILD%" -n %GAME%_modules > "%NX_STAMP%.dry" 2>&1
    findstr /c:"ninja: no work to do" "%NX_STAMP%.dry" >nul 2>&1 && set "NX_NO_WORK=1"
    del "%NX_STAMP%.dry" >nul 2>&1
    if defined NX_NO_WORK (
        echo nxrecomp: %GAME% is up to date, nothing to do
        exit /b 0
    )
)
if defined NX_SKIP_CONFIGURE goto :nx_build
call "%HERE%nx_env.cmd" cmake -S "%HERE%..\games\%GAME%" -B "%NX_BUILD%" -G Ninja -DCMAKE_TOOLCHAIN_FILE="%HERE%..\cmake\clang-cl.cmake" -DCMAKE_BUILD_TYPE=Release -DNX_ROOT="%ROOT%" -DCMAKE_SUPPRESS_REGENERATION=ON -DCMAKE_NINJA_FORCE_RESPONSE_FILE=ON
if errorlevel 1 exit /b 1
if exist "%NX_PY%" "%NX_PY%" "%HERE%configure_stamp.py" "%GAME%" "%HERE%..\games\%GAME%" "%ROOT%" > "%NX_STAMP%" 2>nul
:nx_build
call "%HERE%nx_env.cmd" cmake --build "%NX_BUILD%" --target %GAME%_modules -- -j %NX_JOBS%%ARGS%
exit /b %errorlevel%
