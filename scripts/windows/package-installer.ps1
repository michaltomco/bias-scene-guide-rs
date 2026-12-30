#Requires -Version 5.1
param(
    [string]$MapleDist = "dist\maple-win64",
    [string]$StageDir = "dist\usb-stage",
    [string]$OutDir = "dist",
    [string]$IsccPath = ""
)

$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$MapleDistAbs = if ([System.IO.Path]::IsPathRooted($MapleDist)) { $MapleDist } else { Join-Path $RepoRoot $MapleDist }
$StageDirAbs = if ([System.IO.Path]::IsPathRooted($StageDir)) { $StageDir } else { Join-Path $RepoRoot $StageDir }
$OutDirAbs = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RepoRoot $OutDir }

if (-not $IsccPath) {
    $candidates = @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe"
    )
    $found = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($found) {
        $IsccPath = $found
    } else {
        $cmd = Get-Command iscc.exe -ErrorAction SilentlyContinue
        if ($cmd) { $IsccPath = $cmd.Source }
    }
}

if (-not $IsccPath -or -not (Test-Path $IsccPath)) {
    throw "Inno Setup 6 (ISCC.exe) not found. Install Inno Setup 6 or pass -IsccPath."
}

if (-not (Test-Path (Join-Path $MapleDistAbs "maple.exe"))) {
    throw "Maple dist not found at $MapleDistAbs. Run scripts\windows\build.ps1 first."
}

New-Item -ItemType Directory -Force -Path $OutDirAbs | Out-Null
$IssFile = Join-Path $PSScriptRoot "maple.iss"

Write-Host "==> Compiling Maple-Setup.exe with $IsccPath..."
& $IsccPath `
    "/DMAPLE_DIST=$MapleDistAbs" `
    "/DSTAGE_DIR=$StageDirAbs" `
    "/DOUT_DIR=$OutDirAbs" `
    $IssFile
if ($LASTEXITCODE -ne 0) { throw "ISCC.exe failed with exit code $LASTEXITCODE" }

$SetupExe = Join-Path $OutDirAbs "Maple-Setup.exe"
if (Test-Path $SetupExe) {
    $SizeMb = [math]::Round(((Get-Item $SetupExe).Length / 1MB), 1)
    Write-Host "==> Created $SetupExe ($SizeMb MB)"
}
