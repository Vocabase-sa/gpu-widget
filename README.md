# GPU Widget

Petit widget Windows qui affiche en permanence l'utilisation et la température d'un GPU NVIDIA, dans le style de la tuile GPU du Gestionnaire des tâches : mini-graphe sur 60 secondes, pourcentage et température.

```
┌──────────────────────────────┐
│ ┌──────────┐  GPU            │
│ │   /\  /\ │  RTX 4090       │
│ │__/  \/  \│  88 % (35 °C)   │
│ └──────────┘                 │
└──────────────────────────────┘
```

## Caractéristiques

- Lecture directe via NVML (`nvml.dll`, installée avec le pilote NVIDIA) : aucune dépendance pip, aucun `nvidia-smi` lancé en boucle.
- Fenêtre sans bordure, toujours au premier plan (désactivable), absente de la barre des tâches.
- Déplaçable à la souris ; position mémorisée et ramenée à l'écran si la configuration des moniteurs change.
- Rendu net sur les écrans à 125 % ou 150 %.
- Résiste à un redémarrage du pilote : nouvelle tentative d'initialisation toutes les 5 secondes.
- Instance unique : un second lancement est ignoré.

## Prérequis

- Windows 10 ou 11
- GPU NVIDIA avec un pilote récent
- Python 3.10 ou plus récent, avec tkinter (inclus dans l'installeur officiel python.org)

## Installation

```powershell
git clone https://github.com/Vocabase-sa/gpu-widget.git
cd gpu-widget
powershell -ExecutionPolicy Bypass -File .\install-startup.ps1
```

Le script crée un raccourci `GPU Widget` dans le dossier Démarrage de Windows (lancement via `pythonw.exe`, sans console) puis démarre le widget.

Lancement manuel : `pythonw gpu_widget.py`

## Utilisation

- Clic gauche maintenu : déplacer le widget.
- Clic droit : activer ou désactiver « Toujours au premier plan », ou quitter.

## Configuration

Le fichier `gpu_widget.json` est créé à côté du script dès le premier déplacement :

| Clé | Défaut | Rôle |
|---|---|---|
| `gpu_index` | `0` | Index NVML du GPU à suivre (ordre de `nvidia-smi -L`) |
| `topmost` | `true` | Toujours au premier plan |
| `x`, `y` | coin supérieur droit | Position de la fenêtre |

Les erreurs fatales sont consignées dans `gpu_widget.log`.

## Désinstallation

```powershell
powershell -ExecutionPolicy Bypass -File .\install-startup.ps1 -Uninstall
```

Arrête le widget et supprime le raccourci de démarrage.

## Note sur la mesure

Le pourcentage affiché est celui de NVML (`utilization.gpu`, identique à `nvidia-smi`) : la part du temps pendant laquelle au moins un kernel s'exécute sur le GPU. Le Gestionnaire des tâches calcule le sien à partir des moteurs WDDM (3D, Copy, Compute, etc.) : les deux valeurs sont proches mais peuvent différer, notamment sur des charges CUDA.

## Licence

Distribué sous licence MIT. Voir [LICENSE](LICENSE).
