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

1. Télécharge [**Tableau-Installation.exe**](https://github.com/kuru05/kanban-perso/releases/latest/download/Tableau-Installation.exe).
2. Ouvre-le et suis l'assistant : Suivant, Installer, Terminer.

C'est tout. Il faut Windows 11, mais aucun droit administrateur ni autre outil.

### Si Windows affiche un avertissement

L'application n'est pas signée, donc Windows ne la connaît pas.

- **« Windows a protégé votre ordinateur »** : clique sur **Informations complémentaires**, puis **Exécuter quand même**.
- **Smart App Control** peut la bloquer sans proposer de continuer. Il se règle dans Sécurité Windows > Contrôle des applications et du navigateur > Paramètres de Smart App Control. Attention : le désactiver réduit la protection de tout le PC, et Windows ne permet pas toujours de le réactiver ensuite.

## Raccourcis

| Raccourci | Action |
| --- | --- |
| `Ctrl + Alt + T` | Afficher ou masquer Tableau |
| `Ctrl + Alt + N` | Ajouter une tâche depuis n'importe où |

## Mettre à jour

Télécharge la dernière version avec le même lien et ouvre-la. Tes tâches et tes réglages sont conservés.

## Désinstaller

Paramètres Windows > Applications > Applications installées > Tableau. L'assistant te demande si tu veux garder tes tâches.

## Tes tâches

Elles sont sur ton PC, dans `%APPDATA%\Tableau`, et dans Notion si tu actives la synchro (Réglages > Notion). Pour les transférer sur un autre PC, quitte Tableau sur les deux, puis copie ce dossier.

Tu peux aussi ajouter un deuxième tableau, relié à n'importe quelle base Notion qui a une colonne « Statut » : colle son lien dans Réglages > Notion > Deuxième tableau. Un seul tableau est affiché à la fois.

## Pour les développeurs

Pour compiler l'application et créer l'assistant soi-même, il faut Git, Rust, les Build Tools C++ de Microsoft et Inno Setup :

```powershell
winget install -e --id Git.Git
winget install -e --id Rustlang.Rustup
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--passive --wait --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.26100"
winget install -e --id JRSoftware.InnoSetup
```

Rouvre ensuite PowerShell :

```powershell
git clone https://github.com/kuru05/kanban-perso.git
cd kanban-perso
powershell -ExecutionPolicy Bypass -File .\installateur\creer.ps1
```

L'assistant est créé dans `installateur\sortie`. Pour publier une version : change `version` dans `Cargo.toml` et le texte de `installateur\notes.md`, puis envoie un tag du même numéro, par exemple `v1.0.1`. GitHub crée l'assistant et le met en ligne.
