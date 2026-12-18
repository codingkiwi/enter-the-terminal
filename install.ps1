<#
.SYNOPSIS
    Installs HACKTERM for the current user, or removes it.

.DESCRIPTION
    Builds the optimised program, copies it to a per-user folder and adds a
    Start Menu shortcut. Nothing needs administrator rights. Settings in
    %APPDATA%\hackterm are left alone, including on uninstall.

.EXAMPLE
    .\install.ps1
.EXAMPLE
    .\install.ps1 -Uninstall
#>
param(
    # Remove the program and its shortcut instead of installing.
    [switch]$Uninstall,
    # Use the existing release build instead of building first.
    [switch]$SkipBuild,
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\HackTerm'),
    [string]$ShortcutFolder = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs')
)
$ErrorActionPreference = 'Stop'

$exe = Join-Path $Destination 'hackterm.exe'
$shortcut = Join-Path $ShortcutFolder 'HackTerm.lnk'

if ($Uninstall) {
    if (Test-Path $shortcut) { Remove-Item $shortcut -Confirm:$false }
    if (Test-Path $exe) { Remove-Item $exe -Confirm:$false }
    # Only remove the folder if nothing else was put in it.
    if ((Test-Path $Destination) -and -not (Get-ChildItem $Destination -Force)) {
        Remove-Item $Destination -Confirm:$false
    }
    Write-Host "HACKTERM removed. Settings in $env:APPDATA\hackterm were kept."
    return
}

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $SkipBuild) {
    Push-Location $root
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }
    } finally {
        Pop-Location
    }
}
$built = Join-Path $root 'target\release\hackterm.exe'
if (-not (Test-Path $built)) { throw "No build found at $built. Run without -SkipBuild." }

New-Item -ItemType Directory -Force $Destination | Out-Null
try {
    Copy-Item $built $exe -Force
} catch {
    throw "Could not replace $exe. Close any open HACKTERM windows and run this again."
}

New-Item -ItemType Directory -Force $ShortcutFolder | Out-Null
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
$link.TargetPath = $exe
$link.WorkingDirectory = $env:USERPROFILE
$link.IconLocation = "$exe,0"
$link.Description = 'HACKTERM terminal'
$link.Save()

Write-Host "HACKTERM installed to $exe"
Write-Host "Start it from the Start Menu, or pin it to the taskbar from there."
