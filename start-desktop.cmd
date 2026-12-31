@echo off
setlocal EnableExtensions DisableDelayedExpansion
if not exist "%~dp0Prtools.exe" (
    echo Missing Prtools.exe. Please install the native Windows package.
    goto failed
)
if not exist "%~dp0prtools-worker.exe" (
    echo Missing prtools-worker.exe. Keep both Windows programs together.
    goto failed
)
start "" /D "%~dp0." "%~dp0Prtools.exe"
if not errorlevel 1 exit /b 0
echo Windows could not start Prtools.exe.
:failed
pause
exit /b 1
