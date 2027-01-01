# Takes the pictures in Screenshots again, on Windows: the README, the store
# listings and the website show them. scripts/store-screenshots.sh is the same
# for Linux. The app runs on a made-up library and its window stays hidden, so
# nothing of the user's is read or changed and nothing shows on the screen.
#   scripts\store-screenshots.ps1 [-Out <folder>]
# Needs ETERNAL_API_TOKEN for the CurseForge results. To have GitHub do all of
# it, run the workflow "Take the store screenshots" (screenshots.yml).
param([string]$Out = (Join-Path (Split-Path $PSScriptRoot) "Screenshots"))

$ErrorActionPreference = "Stop"
if (-not $env:ETERNAL_API_TOKEN) { throw "ETERNAL_API_TOKEN is needed for the CurseForge results" }
$repo = Split-Path $PSScriptRoot
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)

# A picture may show this path, so it has no user's name in it.
$root = Join-Path $env:PUBLIC "Games"
if (Test-Path $root) { throw "$root exists. The made-up library goes there, and is deleted afterwards" }
$mc = Join-Path $root ".minecraft"
$shots = Join-Path $root "out"

# New-Pack <name> <Minecraft version> <loader> <number of mods>. Every mod has
# a name and a file, so the app neither looks it up nor reports unknown files.
function New-Pack([string]$Name, [string]$Version, [string]$Loader, [int]$Count) {
    $dir = Join-Path $mc "modpacks\$Name"
    New-Item -ItemType Directory -Force $dir | Out-Null
    $mods = foreach ($i in 1..$Count) {
        [IO.File]::WriteAllText("$dir\mod-$i.jar", "")
        [ordered]@{
            name = "Mod $i"; id = "mod-$i"; downloadCount = 0; version = "1.0.0"
            modType = "Mod"; source = "ModSource.modRinth"; slug = "mod-$i"
            thumbnailUrls = @(); description = ""; license = ""; modIconUrl = ""
            downloadUrl = "https://cdn.modrinth.com/data/fixture/mod-$i.jar"
        }
    }
    $manifest = [ordered]@{
        modConfigVersion = "2"; quadrantVersion = "fixture"; name = $Name
        version = $Version; modLoader = $Loader; mods = @($mods)
    }
    [IO.File]::WriteAllText("$dir\modConfigV2.json", (ConvertTo-Json $manifest -Depth 5))
}
# Set-Synced <name> <id> <time>, matching store_synced() in src/harness/screenshot/samples.rs.
function Set-Synced([string]$Name, [string]$Id, [long]$Time) {
    $synced = ConvertTo-Json ([ordered]@{ last_synced = $Time; modpack_id = $Id })
    [IO.File]::WriteAllText("$mc\modpacks\$Name\quadrantSync.json", $synced)
}
# New-PackFile <path> <size in KiB> <date>
function New-PackFile([string]$Path, [int]$Size, [datetime]$Date) {
    $file = [IO.File]::Create("$mc\$Path")
    $file.SetLength($Size * 1024)
    $file.Close()
    [IO.File]::SetLastWriteTime("$mc\$Path", $Date)
}

$set = @{
    QUADRANT_API_KEY = "dev"; QUADRANT_OAUTH2_CLIENT_ID = "dev"; QUADRANT_OAUTH2_CLIENT_SECRET = "dev"
    QUADRANT_NATIVE_SCREENSHOT_ONLY = "store"; QUADRANT_NATIVE_NO_DIALOG = "1"
}
$before = @{}
foreach ($name in $set.Keys) { $before[$name] = [Environment]::GetEnvironmentVariable($name) }
Push-Location $repo
try {
    foreach ($name in $set.Keys) { [Environment]::SetEnvironmentVariable($name, $set[$name]) }
    cargo build --locked --features screenshot
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
    $exe = Join-Path $target "debug\quadrant_next.exe"

    New-Item -ItemType Directory -Force "$root\data", "$root\prism\instances", "$mc\resourcepacks", "$mc\shaderpacks" | Out-Null
    New-Pack "Optimized 26.4" "26.4" "Fabric" 35
    New-Pack "Create and Friends" "1.21.1" "Fabric" 84
    New-Pack "Vanilla Plus" "1.21.11" "NeoForge" 22
    Set-Synced "Optimized 26.4" "cloud-alpha" 1797867840
    Set-Synced "Create and Friends" "cloud-gamma" 1797612900
    # The applied modpack. Unlike a symbolic link, a junction needs no rights.
    New-Item -ItemType Junction -Path "$mc\mods" -Target "$mc\modpacks\Optimized 26.4" | Out-Null
    New-PackFile "resourcepacks\FreshAnimations_v1.10.5.zip" 631 "2026-12-05 18:20"
    New-PackFile "resourcepacks\FA+All_Extensions-v1.9.2.zip" 372 "2026-12-05 18:21"
    New-PackFile "shaderpacks\ComplementaryReimagined_r5.8.zip" 912 "2026-12-12 20:04"
    New-PackFile "shaderpacks\BSL_v10.1.zip" 1204 "2026-12-12 20:05"
    New-PackFile "shaderpacks\Bliss_v2.1.2.zip" 1741 "2026-12-12 20:07"
    $config = ConvertTo-Json @{ prismLauncherFolder = "$root\prism"; locale = "en" }
    [IO.File]::WriteAllText("$root\data\config.json", $config)

    # Through a pipe, or PowerShell waits neither for it nor for its exit code.
    # Windows PowerShell takes what a program writes to stderr for an error.
    $ErrorActionPreference = "Continue"
    & $exe --data-dir "$root\data" --mc-folder $mc --screenshot $shots 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
    $ErrorActionPreference = "Stop"
    if ($code -ne 0) { throw "the app failed with exit code $code" }

    New-Item -ItemType Directory -Force $Out | Out-Null
    foreach ($i in 1..4) { Copy-Item "$shots\$i.png" $Out }
} finally {
    foreach ($name in $set.Keys) { [Environment]::SetEnvironmentVariable($name, $before[$name]) }
    Pop-Location
    # The link first: an older PowerShell would follow it.
    if (Test-Path "$mc\mods") { [IO.Directory]::Delete("$mc\mods") }
    if (Test-Path $root) { Remove-Item -Recurse -Force $root }
}
