# Installe le widget GPU pour l'utilisateur courant, sans droits administrateur :
# compile (si cargo est présent), copie l'exe dans %LOCALAPPDATA%\Programs\GpuWidget,
# active le lancement au démarrage de Windows puis lance le widget.
#
#   .\install.ps1              installe ou met à jour
#   .\install.ps1 -Uninstall   arrête le widget, retire le démarrage auto et supprime le dossier
#
# Sous Windows PowerShell 5.1 : powershell -ExecutionPolicy Bypass -File .\install.ps1
param([switch]$Uninstall)

$ErrorActionPreference = 'Stop'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\GpuWidget'
$exe = Join-Path $dest 'gpu-widget.exe'

function Stop-Widget {
    Get-Process -Name 'gpu-widget' -ErrorAction SilentlyContinue | ForEach-Object {
        Write-Host "Arrêt du widget en cours (PID $($_.Id))"
        $_ | Stop-Process -Force
        $_.WaitForExit(5000) | Out-Null
    }
}

function Set-Autostart([string]$state) {
    # L'exe écrit lui-même la clé HKCU\...\Run (valeur « GpuWidget ») ; code 0 = succès.
    $p = Start-Process -FilePath $exe -ArgumentList '--autostart', $state -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Échec de --autostart $state (code $($p.ExitCode))" }
}

if ($Uninstall) {
    Stop-Widget
    if (Test-Path $exe) { Set-Autostart 'off' }
    if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }
    Write-Host 'Widget GPU désinstallé.'
    exit 0
}

$built = Join-Path $PSScriptRoot 'target\release\gpu-widget.exe'
if (Get-Command cargo -ErrorAction SilentlyContinue) {
    Push-Location $PSScriptRoot
    try {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "La compilation a échoué (code $LASTEXITCODE)" }
    } finally { Pop-Location }
} elseif (-not (Test-Path $built)) {
    throw 'cargo est introuvable et aucun exe compilé : installer Rust (https://rustup.rs) puis relancer.'
}

Stop-Widget
New-Item -ItemType Directory -Path $dest -Force | Out-Null
Copy-Item $built $exe -Force
Set-Autostart 'on'
Start-Process -FilePath $exe
Write-Host "Widget GPU installé dans $dest et lancé ; il démarrera avec Windows."
