<img src="assets/tableau.png" alt="" width="96">

# Tableau

Un Kanban personnel pour Windows 11 : une fenêtre, un widget sur le bureau et des rappels. Il s'ouvre tout seul au démarrage du PC.

## Installation

Ouvre **PowerShell** et lance les commandes dans l'ordre.

### 1. Installer les outils (une seule fois)

```powershell
winget install -e --id Git.Git
winget install -e --id Rustlang.Rustup
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.26100"
```

Les outils Microsoft pèsent plusieurs Go. Ensuite, **ferme PowerShell et rouvre-le**.

### 2. Télécharger et compiler

```powershell
cd $HOME
git clone https://github.com/kuru05/kanban-perso.git
cd kanban-perso
rustup default stable
cargo build --release
```

Le dépôt est privé : Git peut te demander de te connecter à GitHub. La compilation prend quelques minutes.

### 3. Installer

```powershell
powershell -ExecutionPolicy Bypass -File .\installer.ps1 -Exe .\target\release\tableau.exe
```

C'est prêt : Tableau s'ouvre et apparaît dans le menu Démarrer.

## Si Windows bloque la compilation ou l'application

L'application n'est pas signée, donc **Smart App Control** peut la bloquer. Il se règle dans Sécurité Windows > Contrôle des applications et du navigateur > Paramètres de Smart App Control.

Attention : le désactiver réduit la protection de tout le PC, et Windows ne permet pas toujours de le réactiver ensuite.

## Raccourcis

| Raccourci | Action |
| --- | --- |
| `Ctrl + Alt + T` | Afficher ou masquer Tableau |
| `Ctrl + Alt + N` | Ajouter une tâche depuis n'importe où |

## Mettre à jour

Dans le dossier `kanban-perso`, lance `git pull`, puis `cargo build --release`, puis refais l'étape 3. Tes tâches sont conservées.

## Tes tâches

Elles sont sur ton PC, dans `%APPDATA%\Tableau`, et dans Notion si tu actives la synchro (Réglages > Notion). Pour les transférer sur un autre PC, quitte Tableau sur les deux, puis copie ce dossier.
