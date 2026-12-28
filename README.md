<img src="assets/apercu-github.png" alt="Tableau : un Kanban avec les colonnes À faire, En cours et Terminé">

# Tableau

Un Kanban personnel pour Windows 11 : une fenêtre, un widget sur le bureau et des rappels. Il s'ouvre tout seul au démarrage du PC.

## Aperçu

**Le tableau**, pour tout gérer :

![Fenêtre principale : tâches réparties entre À faire, En cours, Bloqué et Terminé](assets/capture-tableau.png)

**Le widget**, posé sur le bureau derrière tes fenêtres :

![Widget en verre violet sur le fond d'écran, avec les quatre colonnes](assets/capture-widget.jpg)

**La semaine**, avec les échéances et les retards :

![Vue semaine : une colonne par jour, plus une colonne En retard](assets/capture-semaine.png)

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

La compilation prend quelques minutes.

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

Tu peux aussi ajouter un deuxième tableau, relié à n'importe quelle base Notion qui a une colonne « Statut » : colle son lien dans Réglages > Notion > Deuxième tableau. Un seul tableau est affiché à la fois.
