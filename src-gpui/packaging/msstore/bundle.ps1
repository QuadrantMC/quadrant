# Packs the Microsoft Store's .msixbundle from the executables of both
# architectures. The manifest gets the version from src-gpui/Cargo.toml,
# without its channel.
#
#   bundle.ps1 -Binaries <dir> [-OutDir <dir>]
#
# -Binaries holds x64\ and arm64\, each with quadrant_next.exe and
# quadrantmc.exe. Needs msixbundle-cli (`cargo install msixbundle-cli`).
param(
    [Parameter(Mandatory)][string]$Binaries,
    [string]$OutDir = (Join-Path $PSScriptRoot "..\..\target\msstore\bundles")
)

$ErrorActionPreference = "Stop"

$cargoToml = Get-Content -Raw (Join-Path $PSScriptRoot "..\..\Cargo.toml")
$version = [regex]::Match($cargoToml, '(?m)^version = "(\d+\.\d+\.\d+)').Groups[1].Value
if (-not $version) { throw "no version in src-gpui\Cargo.toml" }

$stage = Join-Path $PSScriptRoot "..\..\target\msstore\stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $OutDir | Out-Null

foreach ($arch in "x64", "arm64") {
    $dir = Join-Path $stage $arch
    New-Item -ItemType Directory -Force $dir | Out-Null
    Copy-Item -Recurse (Join-Path $PSScriptRoot "Images") $dir
    foreach ($exe in "quadrant_next.exe", "quadrantmc.exe") {
        Copy-Item (Join-Path $Binaries "$arch\$exe") $dir
    }
    [xml]$manifest = Get-Content -Raw (Join-Path $PSScriptRoot "AppxManifest.xml")
    $manifest.Package.Identity.SetAttribute("ProcessorArchitecture", $arch)
    $manifest.Package.Identity.SetAttribute("Version", "$version.0")
    $manifest.Save((Join-Path (Resolve-Path $dir) "AppxManifest.xml"))
}

msixbundle-cli --out-dir $OutDir --dir-x64 (Join-Path $stage "x64") --dir-arm64 (Join-Path $stage "arm64")
if ($LASTEXITCODE -ne 0) { throw "msixbundle-cli failed with exit code $LASTEXITCODE" }
