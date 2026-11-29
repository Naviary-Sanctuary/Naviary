@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "compiler=%~1"
if "%compiler%"=="" set "compiler=naviary.exe"
if exist "%compiler%" for %%I in ("%compiler%") do set "compiler=%%~fI"
if not defined CLANG set "CLANG=clang.exe"
if not exist "%CLANG%" for %%C in ("%CLANG%") do if not "%%~$PATH:C"=="" set "CLANG=%%~$PATH:C"
set "compare=fc.exe"
set "binary=/b"
for %%C in ("%CLANG%") do if exist "%%~dpC..\busybox\bin\cmp.exe" (
    set "compare=%%~dpC..\busybox\bin\cmp.exe"
    set "binary="
)
if not defined NAVIARY_PYTHON set "NAVIARY_PYTHON=python"
set "sources=%~dp0"
set "work=%TEMP%\naviary-bootstrap-%RANDOM%-%RANDOM%"
if exist "%work%" exit /b 1
mkdir "%work%" || exit /b 1
pushd "%sources%" || exit /b 1
"%compiler%" runtime "%work%"
if errorlevel 1 goto done
"%compiler%" build compiler.navi -o "%work%\stage0.exe"
if errorlevel 1 goto done
for %%S in (1 2 3) do (
    call :stage %%S
    if errorlevel 1 goto done
)
for %%S in (arguments spread_length globals global_cycle defer flock width classes strings optionals floats results collections tuples) do (
    "%compiler%" build %%S.navi -o "%work%\reference.exe"
    if errorlevel 1 goto done
    "%work%\stage3.exe" < %%S.navi > "%work%\sample.c"
    if errorlevel 1 goto done
    "%CLANG%" -std=c11 -O2 -Wall -Werror -I"%work%" "%work%\sample.c" "%work%\libnaviary_runtime.a" -Wl,-Bstatic,-lwinpthread,-Bdynamic -pthread -lm -o "%work%\sample.exe"
    if errorlevel 1 goto done
    setlocal
    if "%%S"=="collections" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="tuples" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="results" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="globals" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="defer" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="floats" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="classes" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="optionals" set "NAVIARY_GC_THRESHOLD=1"
    if "%%S"=="spread_length" (
        "%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" --failure "Naviary runtime error: incorrect number of spread arguments" "%work%\reference.exe" "%work%\sample.exe"
        if errorlevel 1 goto done
    ) else if "%%S"=="global_cycle" (
        "%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" --failure "cyclic global initializer" "%work%\reference.exe" "%work%\sample.exe"
        if errorlevel 1 goto done
    ) else (
        "%work%\reference.exe" > "%work%\expected"
        if errorlevel 1 goto done
        "%work%\sample.exe" > "%work%\actual"
        if errorlevel 1 goto done
        "%compare%" %binary% "%work%\expected" "%work%\actual" > nul
        if errorlevel 1 goto done
    )
    for %%R in (optionals defer globals tuples) do if "%%S"=="%%R" (
        set "NAVIARY_GC_THRESHOLD=16K"
        "%work%\reference.exe" > "%work%\expected"
        if errorlevel 1 goto done
        "%work%\sample.exe" > "%work%\actual"
        if errorlevel 1 goto done
        "%compare%" %binary% "%work%\expected" "%work%\actual" > nul
        if errorlevel 1 goto done
    )
    endlocal
)
"%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" "%compiler%" "%work%\stage3.exe" "%work%"
if errorlevel 1 goto done
if defined NAVIARY_BOOTSTRAP_REPORT (
    "%NAVIARY_PYTHON%" "%sources%..\tests\spec_conformance.py" "%work%\stage3.exe" --bootstrap-report "%work%" "%NAVIARY_BOOTSTRAP_REPORT%"
    if errorlevel 1 goto done
)
echo Three Windows bootstrap stages produced identical C and EXE bytes. All samples matched the seed byte for byte.
:done
set "result=%errorlevel%"
popd
rmdir /s /q "%work%"
exit /b %result%

:stage
set /a previous=%1-1 > nul
"%work%\stage%previous%.exe" < compiler.navi > "%work%\stage.c"
if errorlevel 1 exit /b 1
"%CLANG%" -std=c11 -O2 -Wall -Werror -I"%work%" "%work%\stage.c" "%work%\libnaviary_runtime.a" -Wl,-Bstatic,-lwinpthread,-Bdynamic -pthread -lm -Wl,--no-insert-timestamp -o "%work%\stage.exe"
if errorlevel 1 exit /b 1
copy /b "%work%\stage.c" "%work%\stage%1.c" > nul
if errorlevel 1 exit /b 1
move /y "%work%\stage.exe" "%work%\stage%1.exe" > nul
if errorlevel 1 exit /b 1
if %1==1 exit /b 0
"%compare%" %binary% "%work%\stage%previous%.c" "%work%\stage%1.c" > nul
if errorlevel 1 exit /b 1
"%compare%" %binary% "%work%\stage%previous%.exe" "%work%\stage%1.exe" > nul
exit /b %errorlevel%
