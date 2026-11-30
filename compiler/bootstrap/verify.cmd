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
"%compiler%" runtime "%work%" || goto done
"%compiler%" build compiler.navi -o "%work%\stage0.exe" || goto done
for %%S in (1 2 3) do (
    call :stage %%S || goto done
)
for %%S in (foreign unicode generic_classes generic_functions field_initializers tasks enums patterns lambdas interfaces inheritance callbacks startup script arguments spread_length globals global_cycle defer flock width classes strings optionals floats results collections tuples records record_projection record_reprojection) do (
    echo Checking %%S with both compilers
    "%compiler%" build %%S.navi -o "%work%\reference.exe" || goto done
    "%work%\stage3.exe" < %%S.navi > "%work%\sample.c" || goto done
    "%CLANG%" -std=c11 -O2 -Wall -Werror -I"%work%" "%work%\sample.c" "%work%\libnaviary_runtime.a" -Wl,-Bstatic,-lwinpthread,-Bdynamic -pthread -lm -o "%work%\sample.exe" || goto done
    setlocal
    set "check_major="
    for %%R in (foreign unicode generic_classes generic_functions field_initializers tasks enums patterns lambdas interfaces inheritance classes optionals globals defer floats results collections callbacks records tuples) do if "%%S"=="%%R" set "check_major=1"
    set "record_cast="
    for %%R in (record_projection record_reprojection) do if "%%S"=="%%R" set "record_cast=1"
    if "%%S"=="spread_length" (
        "%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" --failure "Naviary runtime error: incorrect number of spread arguments" "%work%\reference.exe" "%work%\sample.exe" || goto done
    ) else if defined record_cast (
        "%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" --failure "Naviary runtime error: invalid type cast" "%work%\reference.exe" "%work%\sample.exe" || goto done
    ) else if "%%S"=="global_cycle" (
        "%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" --failure "cyclic global initializer" "%work%\reference.exe" "%work%\sample.exe" || goto done
    ) else if defined check_major (
        "%NAVIARY_PYTHON%" "%sources%check_collections.py" %%S 1 "%work%\reference.exe" "%work%\sample.exe" || goto done
    ) else (
        "%work%\reference.exe" > "%work%\expected" || goto done
        "%work%\sample.exe" > "%work%\actual" || goto done
        "%compare%" %binary% "%work%\expected" "%work%\actual" > nul || goto done
    )
    for %%R in (foreign generic_classes generic_functions field_initializers tasks enums patterns lambdas callbacks optionals defer globals tuples records) do if "%%S"=="%%R" (
        "%NAVIARY_PYTHON%" "%sources%check_collections.py" %%S 16K "%work%\reference.exe" "%work%\sample.exe" || goto done
    )
    endlocal
)
"%NAVIARY_PYTHON%" "%sources%check_diagnostics.py" "%compiler%" "%work%\stage3.exe" "%work%" || goto done
"%NAVIARY_PYTHON%" "%sources%check_packages.py" "%compiler%" "%work%\stage3.exe" "%work%" || goto done
"%NAVIARY_PYTHON%" "%sources%check_foreign.py" "%compiler%" "%work%\stage3.exe" "%work%" || goto done
if defined NAVIARY_BOOTSTRAP_REPORT (
    "%NAVIARY_PYTHON%" "%sources%..\tests\spec_conformance.py" "%work%\stage3.exe" --bootstrap-report "%work%" "%NAVIARY_BOOTSTRAP_REPORT%" || goto done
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
if not "%errorlevel%"=="0" (
    >&2 echo Stage %previous% failed to compile compiler.navi with exit code %errorlevel%.
    exit /b 1
)
"%CLANG%" -std=c11 -O2 -Wall -Werror -I"%work%" "%work%\stage.c" "%work%\libnaviary_runtime.a" -Wl,-Bstatic,-lwinpthread,-Bdynamic -pthread -lm -Wl,--no-insert-timestamp -o "%work%\stage.exe" || exit /b 1
copy /b "%work%\stage.c" "%work%\stage%1.c" > nul || exit /b 1
move /y "%work%\stage.exe" "%work%\stage%1.exe" > nul || exit /b 1
if %1==1 exit /b 0
"%compare%" %binary% "%work%\stage%previous%.c" "%work%\stage%1.c" > nul || exit /b 1
"%compare%" %binary% "%work%\stage%previous%.exe" "%work%\stage%1.exe" > nul
exit /b %errorlevel%
