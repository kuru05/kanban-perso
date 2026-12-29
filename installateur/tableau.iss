; Assistant d'installation de Tableau (Inno Setup 6.7 ou plus récent).
; Compilé par creer.ps1, qui fournit Version et Exe. Nom ne change que pour les essais :
; tout ce que l'assistant crée ou supprime en dépend, donc un essai ne touche pas à la vraie appli.
#ifndef Nom
  #define Nom "Tableau"
#endif
#define Icone "tableau-" + Copy(GetSHA256OfFile("..\assets\tableau.ico"), 1, 8) + ".ico"

[Setup]
AppId=kuru05.{#Nom}
AppName={#Nom}
AppVersion={#Version}
AppVerName={#Nom} {#Version}
AppPublisher=kuru05
AppPublisherURL=https://github.com/kuru05/kanban-perso
VersionInfoVersion={#Version}
; Installation pour l'utilisateur courant : aucun droit administrateur demandé.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\{#Nom}
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableWelcomePage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
; L'appli se cache au lieu de se fermer : c'est le code plus bas qui l'arrête.
CloseApplications=no
ChangesAssociations=yes
WizardStyle=modern dynamic
WizardImageFile=bandeau.png
WizardImageFileDynamicDark=bandeau.png
WizardSmallImageFile=..\assets\tableau.png
WizardSmallImageFileDynamicDark=..\assets\tableau.png
SetupIconFile=..\assets\tableau.ico
UninstallDisplayIcon={app}\{#Icone}
UninstallDisplayName={#Nom}
OutputDir=sortie
OutputBaseFilename={#Nom}-Installation
Compression=lzma2/max
SolidCompression=yes

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[Messages]
fr.WelcomeLabel2=Cet assistant installe [name/ver] : un Kanban personnel avec une fenêtre, un widget sur le bureau et des rappels.%n%nTableau s'ouvrira ensuite à chaque démarrage de Windows. Cela se change dans ses réglages.%n%nSi Tableau est déjà installé, il sera mis à jour et vos tâches seront conservées.

[Tasks]
Name: "bureau"; Description: "Créer un raccourci sur le bureau"; Flags: unchecked

[InstallDelete]
Type: files; Name: "{app}\tableau-*.ico"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "tableau.exe"; Flags: ignoreversion
; Windows garde les icônes en cache par nom de fichier : un nom lié au contenu force la mise à jour.
Source: "..\assets\tableau.ico"; DestDir: "{app}"; DestName: "{#Icone}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#Nom}"; Filename: "{app}\tableau.exe"; WorkingDir: "{app}"; IconFilename: "{app}\{#Icone}"
Name: "{userdesktop}\{#Nom}"; Filename: "{app}\tableau.exe"; WorkingDir: "{app}"; IconFilename: "{app}\{#Icone}"; Tasks: bureau

[Run]
Filename: "{app}\tableau.exe"; Description: "Ouvrir Tableau maintenant"; Flags: nowait postinstall skipifsilent
#if Nom == "Tableau"
Filename: "{app}\tableau.exe"; Flags: nowait skipifnotsilent
#endif

[Code]
{ Arrête uniquement l'exemplaire installé dans ce dossier. }
procedure ArreterAppli;
var
  Localisateur, Service, Liste, Processus: Variant;
  Essai, I, Restants: Integer;
begin
  try
    Localisateur := CreateOleObject('WbemScripting.SWbemLocator');
    Service := Localisateur.ConnectServer('.', 'root\CIMV2');
    for Essai := 1 to 20 do
    begin
      Restants := 0;
      Liste := Service.ExecQuery('SELECT * FROM Win32_Process WHERE Name = "tableau.exe"');
      for I := 0 to Liste.Count - 1 do
      begin
        Processus := Liste.ItemIndex(I);
        if not VarIsNull(Processus.ExecutablePath) then
          if CompareText(Processus.ExecutablePath, ExpandConstant('{app}\tableau.exe')) = 0 then
          begin
            Restants := Restants + 1;
            Processus.Terminate();
          end;
      end;
      if Restants = 0 then
        Exit;
      Sleep(250);
    end;
  except
    Log('Arrêt de Tableau impossible : ' + GetExceptionMessage);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  ArreterAppli;
  Result := '';
end;

procedure CurUninstallStepChanged(Etape: TUninstallStep);
var
  Code: Integer;
begin
  if Etape = usUninstall then
    ArreterAppli;
  if Etape <> usPostUninstall then
    Exit;
  RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', '{#Nom}');
  RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\AppUserModelId\{#Nom}.Kanban');
  { En mode silencieux, la réponse est toujours Non : les tâches sont gardées. }
  if SuppressibleMsgBox('Supprimer aussi vos tâches, vos réglages et vos jetons Notion enregistrés sur ce PC ?' + #13#10#13#10
      + 'Choisissez Non pour les retrouver si vous réinstallez Tableau. Ce qui est dans Notion n''est jamais supprimé.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
  begin
    DelTree(ExpandConstant('{userappdata}\{#Nom}'), True, True, True);
    Exec(ExpandConstant('{sys}\cmdkey.exe'), '/delete:{#Nom}.Notion', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Exec(ExpandConstant('{sys}\cmdkey.exe'), '/delete:{#Nom}.Notion.2', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
end;
