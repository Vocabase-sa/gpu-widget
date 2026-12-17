# GPU Widget

Petit widget Windows écrit en Rust qui affiche en permanence l'utilisation et la température du GPU. Il reprend la mesure de la tuile GPU du Gestionnaire des tâches et présente un mini-graphe sur 60 secondes, le pourcentage et la température.

![Widget GPU](docs/widget.png)

## Caractéristiques

- **Même chiffre que le Gestionnaire des tâches** : il lit les compteurs Windows `GPU Engine` (PDH) et retient le moteur le plus chargé (3D, Copy, Video, Compute…) de l'adaptateur suivi. Les processus lancés après le widget sont pris en compte.
- **Température** lue via NVML (`nvml.dll`, installée avec le pilote NVIDIA). Elle passe en ambre à 75 °C et en rouge à 83 °C.
- **Premier plan ou arrière-plan**, à basculer d'un geste : clic sur l'épingle, Ctrl+Alt+Shift+G, double-clic ou menu du clic droit. En arrière-plan, le widget reste sous toutes les fenêtres, comme un gadget de bureau.
- **Style Windows 11** : fond acrylique, coins arrondis, thème clair ou sombre suivi automatiquement (menu compris).
- Absent de la barre des tâches et d'Alt+Tab, il ne prend jamais le focus.
- Déplaçable à la souris. La position est mémorisée et ramenée à l'écran si les moniteurs changent.
- Net à toutes les échelles d'affichage (DPI par moniteur).
- Léger : un exe autonome d'environ 250 Ko, moins de 0,5 % d'un cœur processeur. Le rendu est logiciel pour ne pas charger le GPU mesuré.
- Une seule instance à la fois.

## Prérequis

- Windows 10 (1903 ou plus récent) ou Windows 11 ; l'acrylique demande Windows 11 22H2, sinon le fond est opaque.
- Pour compiler : [Rust](https://rustup.rs) stable et les outils de compilation MSVC (Visual Studio Build Tools, charge de travail « Développement Desktop en C++ »).
- Pour la température : un GPU NVIDIA avec un pilote récent. L'utilisation s'affiche pour tout GPU (AMD, Intel compris) ; sans NVML, la température indique « -- °C ».

## Installation

```powershell
git clone https://github.com/Vocabase-sa/gpu-widget.git
cd gpu-widget
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

Le script fait quatre choses, sans droits administrateur :

1. Il compile l'exe.
2. Il le copie dans `%LOCALAPPDATA%\Programs\GpuWidget`.
3. Il active le lancement au démarrage de Windows : valeur `GpuWidget` de la clé `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
4. Il démarre le widget.

Relancer le script met à jour une installation existante.

## Utilisation

| Action | Effet |
|---|---|
| Clic gauche maintenu | Déplacer le widget |
| Clic sur l'épingle (coin supérieur droit) | Basculer premier plan / arrière-plan |
| Double-clic | Idem |
| Ctrl+Alt+Shift+G | Idem, depuis n'importe quelle application |
| Clic droit | Menu : Premier plan, Arrière-plan, Basculer, Lancer au démarrage de Windows, Quitter |

L'épingle est pleine au premier plan. En arrière-plan, elle n'apparaît, vide, qu'au survol du widget, qui n'est visible que là où aucune fenêtre ne le recouvre.

Si le raccourci est déjà pris par une autre application, il est ignoré et le fait est noté dans `gpu-widget.log`. Le double-clic et le menu restent disponibles.

## Configuration

Le fichier `gpu-widget.ini` se trouve à côté de l'exe. Il est réécrit à chaque changement de plan ou de position, donc il faut le modifier widget arrêté (menu « Quitter »), puis relancer le widget.

| Clé | Défaut | Rôle |
|---|---|---|
| `layer` | `front` | `front` : premier plan ; `back` : arrière-plan |
| `hotkey` | `Ctrl+Alt+Shift+G` | Raccourci global : `Ctrl`, `Alt`, `Shift`, `Win` suivis d'une lettre, d'un chiffre ou de `F1` à `F24`. `none` le désactive. |
| `adapter` | `NVIDIA` | Partie du nom du GPU à suivre (ex. `4090`, `Radeon`, `Intel`). À défaut : le premier GPU NVIDIA, puis le premier GPU matériel. |
| `backdrop` | `acrylic` | `acrylic` (si la transparence Windows est activée) ou `solid` |
| `x`, `y` | coin supérieur droit | Position de la fenêtre, en pixels |

Les erreurs sont consignées dans `gpu-widget.log`, à côté de l'exe (renommé en `.log.old` au-delà de 1 Mo). Pour un diagnostic, lancer le widget avec la variable d'environnement `GPU_WIDGET_TRACE=1` : chaque relevé y est alors noté.

## Note sur la mesure

Le Gestionnaire des tâches ne passe pas par `nvidia-smi`. Pour chaque moteur du GPU, il additionne l'occupation de tous les processus, puis affiche le moteur le plus chargé. Le widget refait exactement ce calcul à partir des compteurs `\GPU Engine(*)\Utilization Percentage`.

La valeur NVML (`utilization.gpu`, celle de `nvidia-smi`) mesure autre chose : la part du temps pendant laquelle au moins un kernel s'exécute. Elle peut s'en écarter nettement. Exemple sur une RTX 4090 en charge, au même instant : 96 % d'après le Gestionnaire des tâches, entre 0 et 56 % d'après NVML.

## Désinstallation

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall
```

La commande arrête le widget, retire le lancement au démarrage et supprime `%LOCALAPPDATA%\Programs\GpuWidget`, configuration comprise.

## Compilation manuelle

```powershell
cargo build --release
.\target\release\gpu-widget.exe
```

`gpu-widget.exe --autostart on` (ou `off`) active ou retire le lancement au démarrage de l'exe ainsi appelé.

| Fichier | Rôle |
|---|---|
| `src/main.rs` | Fenêtre Win32, menu, raccourci, premier plan / arrière-plan |
| `src/gpu.rs` | Choix de l'adaptateur (DXGI), utilisation (PDH), température (NVML) |
| `src/render.rs` | Rendu Direct2D / DirectWrite de la tuile |
| `src/theme.rs` | Thème clair / sombre, acrylique DWM, palette |
| `src/config.rs` | Lecture et écriture de `gpu-widget.ini` |
| `src/autostart.rs` | Lancement au démarrage de Windows |

## Licence

Distribué sous licence MIT. Voir [LICENSE](LICENSE).
