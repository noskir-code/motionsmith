# Build a portable Motionsmith folder (and zip) on Windows.
#
#   powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -FFmpegDir C:\ffmpeg
#
# Needs: Rust (MSVC toolchain), Visual Studio Build Tools (C++), CMake, LLVM
# (for libclang: winget install LLVM.LLVM) and a *shared* FFmpeg 6.0 – 9.0
# build with include\, lib\ and bin\ folders, e.g. the "win64-gpl-shared"
# packages from https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases or the
# "full_build-shared" ones from https://www.gyan.dev/ffmpeg/builds/.
#
# Result: target\release\Motionsmith\ with motionsmith.exe, the FFmpeg DLLs
# and ffmpeg.exe (used for exporting), plus target\release\Motionsmith-win64.zip
# (under CARGO_TARGET_DIR instead of target\ when that is set).
#
# If the build fails in whisper-rs-sys with "FTK1011 ... cannot find the path
# specified", the build folder's path is too long for Windows (260 characters):
# build in a short folder, e.g.  $env:CARGO_TARGET_DIR = "C:\t"
param(
    [Parameter(Mandatory = $true)][string]$FFmpegDir
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")

$env:FFMPEG_DIR = (Resolve-Path $FFmpegDir).Path
if (-not $env:LIBCLANG_PATH -and (Test-Path "C:\Program Files\LLVM\bin")) {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$rel = Join-Path $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }) "release"
$out = Join-Path $rel "Motionsmith"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory $out | Out-Null
Copy-Item (Join-Path $rel "motionsmith.exe") $out
Copy-Item (Join-Path $env:FFMPEG_DIR "bin\*.dll") $out
Copy-Item (Join-Path $env:FFMPEG_DIR "bin\ffmpeg.exe") $out
foreach ($f in "README.md", "about.ini") { if (Test-Path $f) { Copy-Item $f $out } }

$zip = Join-Path $rel "Motionsmith-win64.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path "$out\*" -DestinationPath $zip
Write-Host "Built $out and $zip"
