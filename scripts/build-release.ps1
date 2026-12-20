param(
    [switch]$SkipChecks
)

$ErrorActionPreference = 'Stop'

$ProjectRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $ProjectRoot 'env.ps1')

Push-Location $ProjectRoot
try {
    if (-not $SkipChecks) {
        Write-Host "`n[1/3] Running cargo fmt --check..." -ForegroundColor Cyan
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        Write-Host "[2/3] Running cargo clippy..." -ForegroundColor Cyan
        cargo clippy --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "[3/3] Building release binary..." -ForegroundColor Cyan
    cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $DistDir = Join-Path $ProjectRoot 'dist'
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

    $SourceExe = Join-Path $ProjectRoot 'target\release\picopin.exe'
    $TargetExe = Join-Path $DistDir 'PicoPin.exe'
    $LegacyOld = Join-Path $DistDir 'PicoPin.old.exe'
    $StageOld  = Join-Path $ProjectRoot 'target\picopin.running.old.exe'
    Remove-Item -Force $LegacyOld -ErrorAction SilentlyContinue
    Remove-Item -Force $StageOld -ErrorAction SilentlyContinue
    try {
        Copy-Item -Force $SourceExe $TargetExe
    } catch {
        Write-Host "  [Note] PicoPin.exe is currently running; rotating active binary out of dist/..." -ForegroundColor Yellow
        Move-Item -Force $TargetExe $StageOld
        Copy-Item -Force $SourceExe $TargetExe
    }

    # Notify Windows Explorer Shell to flush cached .exe icon thumbnails immediately
    try {
        Add-Type -Namespace Win32 -Name NativeShell -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("shell32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern void SHChangeNotify(int wEventId, uint uFlags, string dwItem1, System.IntPtr dwItem2);
[System.Runtime.InteropServices.DllImport("shell32.dll")]
public static extern void SHChangeNotify(int wEventId, uint uFlags, System.IntPtr dwItem1, System.IntPtr dwItem2);
"@ -ErrorAction SilentlyContinue
        [Win32.NativeShell]::SHChangeNotify(0x00002000, 0x0005, $TargetExe, [IntPtr]::Zero)
        [Win32.NativeShell]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)
        $ie4u = Join-Path $env:SystemRoot 'System32\ie4uinit.exe'
        if (Test-Path $ie4u) {
            & $ie4u -show | Out-Null
        }
    } catch {}

    $Info = Get-Item $TargetExe
    $SizeKB = [math]::Round($Info.Length / 1KB, 1)
    $SizeMB = [math]::Round($Info.Length / 1MB, 2)
    $Hash = (Get-FileHash -Algorithm SHA256 $TargetExe).Hash

    Write-Host "`n[PicoPin] Local release build succeeded!" -ForegroundColor Green
    Write-Host "  Output : $TargetExe"
    Write-Host "  Size   : $SizeKB KB ($SizeMB MB)"
    Write-Host "  SHA256 : $Hash"
} finally {
    Pop-Location
}
