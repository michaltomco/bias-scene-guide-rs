#Requires -Version 5.1
param(
    [string]$OutDir = "dist\maple-win64",
    [string]$MsysRoot = "C:\msys64",
    [string]$Subsys = "mingw64",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$OutPath = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RepoRoot $OutDir }
$SubsysRoot = Join-Path $MsysRoot $Subsys
$SubsysBin = Join-Path $SubsysRoot "bin"

if (-not (Test-Path $SubsysBin)) {
    throw "MSYS2 $Subsys bin directory not found at $SubsysBin. Install MSYS2 and $Subsys GTK4 packages first."
}

$env:PATH = "$SubsysBin;$env:PATH"
$env:PKG_CONFIG_PATH = Join-Path $SubsysRoot "lib\pkgconfig"
$env:PKG_CONFIG_ALLOW_CROSS = "1"

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "==> Building maple.exe (release)..."
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    }

    $MapleExe = Join-Path $RepoRoot "target\release\maple.exe"
    if (-not (Test-Path $MapleExe)) {
        throw "Built binary not found at $MapleExe"
    }

    Write-Host "==> Preparing $OutPath..."
    if (Test-Path $OutPath) { Remove-Item -Recurse -Force $OutPath }
    New-Item -ItemType Directory -Force -Path $OutPath | Out-Null

    Copy-Item -Force $MapleExe (Join-Path $OutPath "maple.exe")

    $MapleIco = Join-Path $RepoRoot "assets\icons\maple.ico"
    if (Test-Path $MapleIco) {
        Copy-Item -Force $MapleIco (Join-Path $OutPath "maple.ico")
    }

    # Copy bundled media helpers directly alongside maple.exe so all MSYS2 DLLs resolve in one directory.
    $BundledTools = @("mpv.exe", "ffmpeg.exe", "ffprobe.exe")
    $ScanTargets = [System.Collections.Generic.List[string]]::new()
    $ScanTargets.Add((Join-Path $OutPath "maple.exe"))
    foreach ($tool in $BundledTools) {
        $src = Join-Path $SubsysBin $tool
        if (Test-Path $src) {
            $dst = Join-Path $OutPath $tool
            Copy-Item -Force $src $dst
            $ScanTargets.Add($dst)
            Write-Host "    Bundled $tool"
        } else {
            Write-Warning "$tool not found in $SubsysBin (optional at build time, required at runtime)"
        }
    }

    # Collect transitive MSYS2 DLL dependencies via ldd.
    $Ldd = Join-Path $MsysRoot "usr\bin\ldd.exe"
    if (-not (Test-Path $Ldd)) {
        throw "ldd.exe not found at $Ldd"
    }
    Write-Host "==> Collecting $Subsys DLL dependencies..."
    $DllPattern = "=>\s+(/$([regex]::Escape($Subsys))/bin/[^\s]+\.dll)"
    $CopiedDlls = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($target in $ScanTargets) {
        $lines = & $Ldd $target 2>$null
        foreach ($line in $lines) {
            if ($line -match $DllPattern) {
                $rel = $matches[1].TrimStart('/') -replace '/', '\'
                $dllSrc = Join-Path $MsysRoot $rel
                if ((Test-Path $dllSrc) -and $CopiedDlls.Add($dllSrc)) {
                    $dllName = Split-Path -Leaf $dllSrc
                    Copy-Item -Force $dllSrc (Join-Path $OutPath $dllName)
                }
            }
        }
    }
    Write-Host "    Copied $($CopiedDlls.Count) DLL(s)."

    # Copy GLib schemas.
    $SchemaSrc = Join-Path $SubsysRoot "share\glib-2.0\schemas"
    if (Test-Path $SchemaSrc) {
        $SchemaDst = Join-Path $OutPath "share\glib-2.0\schemas"
        New-Item -ItemType Directory -Force -Path $SchemaDst | Out-Null
        Copy-Item -Recurse -Force (Join-Path $SchemaSrc "*") $SchemaDst
        $GlibCompile = Join-Path $SubsysBin "glib-compile-schemas.exe"
        if (Test-Path $GlibCompile) {
            & $GlibCompile $SchemaDst
        }
    }

    # Copy gdk-pixbuf loaders and cache.
    $PixbufSrc = Join-Path $SubsysRoot "lib\gdk-pixbuf-2.0"
    if (Test-Path $PixbufSrc) {
        $PixbufDst = Join-Path $OutPath "lib\gdk-pixbuf-2.0"
        New-Item -ItemType Directory -Force -Path $PixbufDst | Out-Null
        Copy-Item -Recurse -Force (Join-Path $PixbufSrc "*") $PixbufDst
    }

    # Copy Adwaita & hicolor icon themes (required by GTK4 file dialogs / fallback UI).
    foreach ($theme in @("hicolor", "Adwaita")) {
        $IconSrc = Join-Path $SubsysRoot "share\icons\$theme"
        if (Test-Path $IconSrc) {
            $IconDst = Join-Path $OutPath "share\icons\$theme"
            New-Item -ItemType Directory -Force -Path $IconDst | Out-Null
            Copy-Item -Recurse -Force (Join-Path $IconSrc "*") $IconDst
        }
    }

    # Copy gspawn helpers if needed by GIO/GTK4.
    foreach ($helper in @("gspawn-win64-helper.exe", "gspawn-win64-helper-console.exe")) {
        $helperSrc = Join-Path $SubsysBin $helper
        if (Test-Path $helperSrc) {
            Copy-Item -Force $helperSrc (Join-Path $OutPath $helper)
        }
    }

    $SizeMb = [math]::Round(((Get-ChildItem -Recurse -File $OutPath | Measure-Object -Property Length -Sum).Sum / 1MB), 1)
    Write-Host "==> Done! Staged $OutPath ($SizeMb MB)."
}
finally {
    Pop-Location
}
