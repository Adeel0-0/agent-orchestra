# Installs Orchestra from the given setup file, starts it, installs it again over the running app, and
# removes it. For GitHub's machines only, as it changes the current user's programs.
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'This test installs and removes programs: only for GitHub''s machines.' }

$folder = Join-Path $env:LOCALAPPDATA 'Orchestra'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Orchestra'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Orchestra.lnk'
$data = Join-Path ([IO.Path]::GetTempPath()) ('orchestra-data-' + [guid]::NewGuid())
$env:ORCHESTRA_DESKTOP_DATA = $data

function Check([bool] $Right, [string] $What) {
    if (-not $Right) { throw "Not so: $What" }
    Write-Host "ok: $What"
}
function Run([string] $Program, [string[]] $With) {
    $run = Start-Process -FilePath $Program -ArgumentList $With -PassThru
    if (-not $run.WaitForExit(120000)) { $run.Kill(); throw "$Program did not end" }
    Check ($run.ExitCode -eq 0) "$(Split-Path $Program -Leaf) $With ends with 0 (it was $($run.ExitCode))"
}
function Wait-For([string] $What, [scriptblock] $Until) {
    $end = (Get-Date).AddSeconds(60)
    while (-not (& $Until)) {
        if ((Get-Date) -gt $end) { throw "Waited in vain: $What" }
        Start-Sleep -Milliseconds 200
    }
    Write-Host "ok: $What"
}
function Get-App {
    Get-Process -Name 'orchestra-desktop' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq (Join-Path $folder 'orchestra-desktop.exe') } | Select-Object -First 1
}
function Start-App {
    Start-Process -FilePath (Join-Path $folder 'Orchestra.exe')
    Wait-For 'the app runs' { $null -ne (Get-App) }
    # The window comes after the server: it shows the server's page.
    Wait-For 'its window is there' { $app = Get-App; $app -and $app.MainWindowTitle -eq 'Orchestra' }
    $app = Get-App
    $ports = @(Get-NetTCPConnection -State Listen -OwningProcess $app.Id -ErrorAction SilentlyContinue)
    Check ($ports.Count -ge 1) 'its server listens'
    Check (-not ($ports | Where-Object LocalAddress -ne '127.0.0.1')) 'only this computer can reach it'
    $app
}

Check (-not (Test-Path $folder) -and -not (Test-Path $entry)) 'Orchestra is not installed yet'

Run $Setup @('/S')
foreach ($file in 'Orchestra.exe', 'orchestra-desktop.exe', 'THIRD-PARTY-LICENSES.txt', 'uninstall.exe') {
    Check (Test-Path (Join-Path $folder $file)) "$file is installed"
}
$version = [regex]::Match($Setup, '-v(.+)-windows-').Groups[1].Value
foreach ($file in 'Orchestra.exe', 'orchestra-desktop.exe') {
    $shown = (Get-Item (Join-Path $folder $file)).VersionInfo.ProductVersion
    Check ($shown -eq $version) "$file has the version $version (it shows $shown)"
}
Check (Test-Path $shortcut) 'it is in the Start menu'
Check (Test-Path $entry) 'Windows lists it as installed'

$first = Start-App
Check (Test-Path $data) 'it uses the data folder it was given'

# Its file is in use now: without the check in hooks.nsh this fails.
Run $Setup @('/S')
Check $first.WaitForExit(10000) 'an update ends the app that runs'
$second = Start-App

Run (Join-Path $folder 'uninstall.exe') @('/S', "_?=$folder")
Check $second.WaitForExit(10000) 'removing it ends the app that runs'
Check (-not (Test-Path (Join-Path $folder 'orchestra-desktop.exe'))) 'the app is removed'
Check (-not (Test-Path (Join-Path $folder 'Orchestra.exe'))) 'its starter is removed'
Check (-not (Test-Path $shortcut)) 'the Start menu entry is removed'
Check (-not (Test-Path $entry)) 'Windows no longer lists it'
Check (Test-Path $data) "the user's data is still there"
Remove-Item -Recurse -Force $data
# Run in place (`_?=`, so that this test can wait for it), the uninstaller can't delete itself.
$left = @(Get-ChildItem -Recurse -File $folder | ForEach-Object Name)
Check (($left -join ' ') -eq 'uninstall.exe') "only the uninstaller is left ($left)"
Remove-Item -Recurse -Force $folder
