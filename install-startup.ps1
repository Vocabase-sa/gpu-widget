<#
.SYNOPSIS
    Installe ou retire le lancement automatique du widget GPU à l'ouverture de session Windows.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install-startup.ps1
    Crée le raccourci dans le dossier Démarrage et lance le widget.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\install-startup.ps1 -Uninstall
    Arrête le widget et supprime le raccourci.
#>
param([switch]$Uninstall)

$ErrorActionPreference = 'Stop'
$startup = [Environment]::GetFolderPath('Startup')
$lnkPath = Join-Path $startup 'GPU Widget.lnk'
$script  = Join-Path $PSScriptRoot 'gpu_widget.py'

if ($Uninstall) {
    Get-CimInstance Win32_Process -Filter "Name LIKE 'python%' OR Name LIKE 'pyw%'" |
        Where-Object { $_.CommandLine -like '*gpu_widget.py*' } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force; "Widget arrêté (PID $($_.ProcessId))." }
    if (Test-Path $lnkPath) {
        Remove-Item $lnkPath
        "Raccourci supprimé : $lnkPath"
    } else {
        "Aucun raccourci à supprimer."
    }
    return
}

if (-not (Test-Path $script)) { throw "gpu_widget.py introuvable à côté de ce script." }

# pythonw.exe (sans console) en priorité, sinon le lanceur pyw.exe
$pyw = Get-Command pythonw.exe -ErrorAction SilentlyContinue
if (-not $pyw) { $pyw = Get-Command pyw.exe -ErrorAction SilentlyContinue }
if (-not $pyw) { throw "pythonw.exe introuvable : installe Python 3.10+ (avec tkinter) et ajoute-le au PATH." }

$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut($lnkPath)
$lnk.TargetPath = $pyw.Source
$lnk.Arguments = "`"$script`""
$lnk.WorkingDirectory = $PSScriptRoot
$lnk.Description = 'Widget utilisation GPU NVIDIA'
$lnk.Save()
"Raccourci créé : $lnkPath"
"  -> $($pyw.Source) `"$script`""

# Instance unique : sans effet si le widget tourne déjà
Start-Process -FilePath $pyw.Source -ArgumentList "`"$script`"" -WorkingDirectory $PSScriptRoot
"Widget lancé."
