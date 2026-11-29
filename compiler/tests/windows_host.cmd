@echo off
setlocal EnableExtensions
set "compiler=%~1"
if "%compiler%"=="" set "compiler=naviary.exe"
if exist "%compiler%" for %%I in ("%compiler%") do set "compiler=%%~fI"
if not defined CLANG set "CLANG=clang.exe"
set "sources=%~dp0"
set "work=%TEMP%\naviary-windows-%RANDOM%-%RANDOM%"
if exist "%work%" exit /b 1
mkdir "%work%" || exit /b 1
pushd "%work%" || exit /b 1
"%CLANG%" -std=c11 -O2 -Wall -Werror -DNAVIARY_DLL_BRIDGE -c "%sources%windows_host.c" -o bridge.o
if errorlevel 1 goto done
"%compiler%" lib "%sources%windows_host.nv" --link bridge.o -o birds.dll
if errorlevel 1 goto done
"%CLANG%" -std=c11 -O2 -Wall -Werror -I. "%sources%windows_host.c" -o windows_host.exe
if errorlevel 1 goto done
set "NAVIARY_GC_THRESHOLD=1"
windows_host.exe
:done
set "result=%errorlevel%"
popd
rmdir /s /q "%work%"
exit /b %result%
