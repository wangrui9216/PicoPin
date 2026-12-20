@echo off
REM PicoPin local Rust toolchain activation script (Command Prompt)
REM Usage: call env.cmd

set "PICOPIN_ROOT=%~dp0"
if "%PICOPIN_ROOT:~-1%"=="\" set "PICOPIN_ROOT=%PICOPIN_ROOT:~0,-1%"

set "RUSTUP_HOME=%PICOPIN_ROOT%\.rust\rustup"
set "CARGO_HOME=%PICOPIN_ROOT%\.rust\cargo"
set "CARGO_TARGET_DIR=%PICOPIN_ROOT%\target"
set "RUSTUP_DIST_SERVER=https://rsproxy.cn"
set "RUSTUP_UPDATE_ROOT=https://rsproxy.cn/rustup"
set "TEMP=%PICOPIN_ROOT%\.rust\tmp"
set "TMP=%PICOPIN_ROOT%\.rust\tmp"

if not exist "%TEMP%" mkdir "%TEMP%"

REM Auto-discover latest MSVC & Windows SDK if LIB is unset
if not defined LIB (
    set "MSVC_DIR="
    for %%R in (
        "C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Tools\MSVC"
        "C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Tools\MSVC"
        "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC"
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC"
    ) do (
        if not defined MSVC_DIR if exist "%%~R" (
            for /f "delims=" %%V in ('dir /b /ad /o-n "%%~R" 2^>nul') do (
                if not defined MSVC_DIR if exist "%%~R\%%V\bin\Hostx64\x64\link.exe" (
                    set "MSVC_DIR=%%~R\%%V"
                )
            )
        )
    )

    set "SDK_ROOT=C:\Program Files (x86)\Windows Kits\10"
    set "SDK_VER="
    if exist "%SDK_ROOT%\Lib" (
        for /f "delims=" %%S in ('dir /b /ad /o-n "%SDK_ROOT%\Lib" 2^>nul') do (
            if not defined SDK_VER set "SDK_VER=%%S"
        )
    )

    if defined MSVC_DIR if defined SDK_VER (
        set "PATH=%MSVC_DIR%\bin\Hostx64\x64;%SDK_ROOT%\bin\%SDK_VER%\x64;%PATH%"
        set "LIB=%MSVC_DIR%\lib\x64;%SDK_ROOT%\Lib\%SDK_VER%\ucrt\x64;%SDK_ROOT%\Lib\%SDK_VER%\um\x64"
        set "INCLUDE=%MSVC_DIR%\include;%SDK_ROOT%\Include\%SDK_VER%\ucrt;%SDK_ROOT%\Include\%SDK_VER%\um;%SDK_ROOT%\Include\%SDK_VER%\shared;%SDK_ROOT%\Include\%SDK_VER%\winrt;%SDK_ROOT%\Include\%SDK_VER%\cppwinrt"
    )
)

echo %PATH% | find /I "%CARGO_HOME%\bin" >nul || set "PATH=%CARGO_HOME%\bin;%PATH%"

echo [PicoPin] Local Rust environment activated (off C: drive)
echo   RUSTUP_HOME      = %RUSTUP_HOME%
echo   CARGO_HOME       = %CARGO_HOME%
echo   CARGO_TARGET_DIR = %CARGO_TARGET_DIR%
rustc --version
cargo --version
