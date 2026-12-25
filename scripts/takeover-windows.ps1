# Checks that Quadrant's setup installs over the Tauri app's the way the Tauri
# updater runs it (`/P /R /UPDATE /ARGS`): the Tauri app comes from its real
# release, and the update has to land in its folder, uninstall entry, PATH
# entry and shortcuts. Then it uninstalls and checks nothing is left.
#
#   takeover-windows.ps1 -Setup <new x64 setup> [-TauriVersion 27.1.0-preview.7]
#
# The setup relaunches the app, which then runs on this user's data folder, as
# after a real update. So it refuses to run where Quadrant is or was used.
param(
    [Parameter(Mandatory)][string]$Setup,
    [string]$TauriVersion = "27.1.0-preview.7"
)

$ErrorActionPreference = "Stop"
$installDir = Join-Path $env:LOCALAPPDATA "Quadrant"
$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Quadrant"
$programs = [Environment]::GetFolderPath("Programs")
$startMenu = Join-Path $programs "Quadrant.lnk"
$desktop = Join-Path ([Environment]::GetFolderPath("Desktop")) "Quadrant.lnk"
$exe = Join-Path $installDir "quadrant_next.exe"
$dataDir = Join-Path $env:APPDATA "dev.mrquantumoff.mcmodpackmanager"

function Check([bool]$Ok, [string]$Text) {
    if (-not $Ok) { throw "FAILED: $Text" }
    Write-Host "ok: $Text" -ForegroundColor Green
}
function WaitFor([scriptblock]$Condition, [string]$Text) {
    $deadline = (Get-Date).AddSeconds(120)
    while (-not (& $Condition)) {
        if ((Get-Date) -gt $deadline) { throw "timed out waiting for: $Text" }
        Start-Sleep -Milliseconds 500
    }
}
function UserPathCount {
    $path = [Environment]::GetEnvironmentVariable("Path", "User")
    @(($path -split ";") | Where-Object { $_.Trim().TrimEnd("\") -ieq $installDir }).Count
}
function Running { Get-Process quadrant_next -ErrorAction SilentlyContinue | Where-Object { $_.Path -ieq $exe } }
function Shortcuts { @(Get-ChildItem $programs -Recurse -Filter "Quadrant*.lnk").Count }

foreach ($path in $installDir, $uninstallKey, $dataDir) {
    if (Test-Path $path) { throw "Quadrant is or was used here ($path); run this on a clean machine" }
}
$work = Join-Path ([IO.Path]::GetTempPath()) "quadrant-takeover"
New-Item -ItemType Directory -Force $work | Out-Null
$tauriSetup = Join-Path $work "tauri-setup.exe"
Invoke-WebRequest "https://github.com/QuadrantMC/quadrant/releases/download/v$TauriVersion/Quadrant_${TauriVersion}_x64-setup.exe" -OutFile $tauriSetup -MaximumRetryCount 5 -RetryIntervalSec 10

Start-Process $tauriSetup -ArgumentList "/S" -Wait
Check ((Get-ItemProperty $uninstallKey).DisplayVersion -eq $TauriVersion) "the Tauri app $TauriVersion is installed"
Check ((Test-Path "$installDir\_up_") -and (Test-Path $startMenu) -and (Test-Path $desktop) -and ((UserPathCount) -eq 1)) "with its resources, shortcuts and PATH entry"
# A shortcut the user removed stays removed.
Remove-Item $desktop

$new = (Get-Item $Setup).VersionInfo.ProductVersion.Trim()
# Not -Wait: that also waits for the app the setup starts, which keeps running.
$update = Start-Process $Setup -ArgumentList "/P", "/R", "/UPDATE", "/ARGS" -PassThru
WaitFor { $update.HasExited } "the setup"
Check ((Get-Item $exe).VersionInfo.ProductVersion.Trim() -eq $new) "the installed exe is $new"
Check ((Get-ItemProperty $uninstallKey).DisplayVersion -eq $new) "the uninstall entry says $new"
Check (Test-Path "$installDir\quadrantmc.exe") "quadrantmc is beside it"
foreach ($file in $exe, "$installDir\quadrantmc.exe") {
    $imports = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($file)) -match "VCRUNTIME140\.dll"
    Check (-not $imports) "$(Split-Path -Leaf $file) runs without the Visual C++ redistributable"
}
Check (-not (Test-Path "$installDir\_up_")) "the Tauri app's resources are gone"
Check ((Shortcuts) -eq 1 -and (Test-Path $startMenu)) "there is one Start menu shortcut, the Tauri app's"
Check (-not (Test-Path $desktop)) "the removed desktop shortcut stayed removed"
Check ((UserPathCount) -eq 1) "the install folder is on the user's PATH once"
foreach ($scheme in "quadrantnext", "curseforge", "modrinth") {
    Check ((Get-ItemProperty "HKCU:\Software\Classes\$scheme\shell\open\command")."(default)" -eq "`"$exe`" `"%1`"") "$scheme links open it"
}
WaitFor { Running } "the setup to start the app"
Start-Sleep -Seconds 10
Check ($null -ne (Running) -and -not (Test-Path "$dataDir\crash.log")) "the setup started it and it keeps running"
Running | Stop-Process -Force
WaitFor { -not (Running) } "the app to stop"

Start-Process "$installDir\uninstall.exe" -ArgumentList "/S" -Wait
WaitFor { -not (Test-Path $installDir) } "the uninstaller"
Start-Sleep -Seconds 2
Check (-not (Test-Path $uninstallKey) -and (Shortcuts) -eq 0 -and (UserPathCount) -eq 0) "uninstalling leaves no entry, shortcut or PATH entry"
Write-Host "All checks passed" -ForegroundColor Green
