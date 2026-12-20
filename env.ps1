# PicoPin local Rust toolchain activation script (PowerShell)
# Usage (dot-source so variables persist in current shell):
#   . .\env.ps1

$ProjectRoot = $PSScriptRoot
$RustRoot    = Join-Path $ProjectRoot '.rust'
$RustupHome  = Join-Path $RustRoot 'rustup'
$CargoHome   = Join-Path $RustRoot 'cargo'
$CargoBin    = Join-Path $CargoHome 'bin'
$TempDir     = Join-Path $RustRoot 'tmp'

if (-not (Test-Path $TempDir)) {
    New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
}

$env:RUSTUP_HOME        = $RustupHome
$env:CARGO_HOME         = $CargoHome
$env:CARGO_TARGET_DIR   = Join-Path $ProjectRoot 'target'
$env:RUSTUP_DIST_SERVER = 'https://rsproxy.cn'
$env:RUSTUP_UPDATE_ROOT = 'https://rsproxy.cn/rustup'
$env:TEMP               = $TempDir
$env:TMP                = $TempDir

function Add-PathEntry {
    param([string]$Entry)
    if ($Entry -and (Test-Path $Entry)) {
        $parts = $env:PATH -split ';'
        if ($parts -notcontains $Entry) {
            $env:PATH = "$Entry;$env:PATH"
        }
    }
}

# Auto-discover MSVC & Windows SDK if LIB is not already initialized (e.g., plain/sandboxed shells)
if (-not $env:LIB) {
    $vsRoots = @(
        'C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Tools\MSVC',
        'C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Tools\MSVC',
        'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC',
        'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC'
    )

    $msvcDir = $null
    foreach ($root in $vsRoots) {
        if (Test-Path $root) {
            $latest = Get-ChildItem -Directory $root -ErrorAction SilentlyContinue |
                Sort-Object { try { [version]$_.Name } catch { [version]'0.0' } } -Descending |
                Select-Object -First 1
            if ($latest -and (Test-Path (Join-Path $latest.FullName 'bin\Hostx64\x64\link.exe'))) {
                $msvcDir = $latest.FullName
                break
            }
        }
    }

    $sdkRoot = 'C:\Program Files (x86)\Windows Kits\10'
    $sdkVer = $null
    if (Test-Path (Join-Path $sdkRoot 'Lib')) {
        $latestSdk = Get-ChildItem -Directory (Join-Path $sdkRoot 'Lib') -ErrorAction SilentlyContinue |
            Sort-Object { try { [version]$_.Name } catch { [version]'0.0' } } -Descending |
            Select-Object -First 1
        if ($latestSdk) {
            $sdkVer = $latestSdk.Name
        }
    }

    if ($msvcDir -and $sdkVer) {
        Add-PathEntry (Join-Path $sdkRoot "bin\$sdkVer\x64")
        Add-PathEntry (Join-Path $msvcDir 'bin\Hostx64\x64')

        $libPaths = @(
            (Join-Path $msvcDir 'lib\x64'),
            (Join-Path $sdkRoot "Lib\$sdkVer\ucrt\x64"),
            (Join-Path $sdkRoot "Lib\$sdkVer\um\x64")
        ) | Where-Object { Test-Path $_ }
        $env:LIB = $libPaths -join ';'

        $incPaths = @(
            (Join-Path $msvcDir 'include'),
            (Join-Path $sdkRoot "Include\$sdkVer\ucrt"),
            (Join-Path $sdkRoot "Include\$sdkVer\um"),
            (Join-Path $sdkRoot "Include\$sdkVer\shared"),
            (Join-Path $sdkRoot "Include\$sdkVer\winrt"),
            (Join-Path $sdkRoot "Include\$sdkVer\cppwinrt")
        ) | Where-Object { Test-Path $_ }
        $env:INCLUDE = $incPaths -join ';'
    }
}

Add-PathEntry $CargoBin

Write-Host "[PicoPin] Local Rust environment activated (off C: drive)" -ForegroundColor Green
Write-Host "  RUSTUP_HOME      = $env:RUSTUP_HOME"
Write-Host "  CARGO_HOME       = $env:CARGO_HOME"
Write-Host "  CARGO_TARGET_DIR = $env:CARGO_TARGET_DIR"

if (Test-Path (Join-Path $CargoBin 'rustc.exe')) {
    & (Join-Path $CargoBin 'rustc.exe') --version
    & (Join-Path $CargoBin 'cargo.exe') --version
} else {
    Write-Warning "Local Rust toolchain not found at $CargoBin"
}
