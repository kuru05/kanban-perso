# Installe Tableau pour l'utilisateur courant : copie, raccourci du menu Démarrer, lancement.
# L'application s'inscrit elle-même au démarrage de Windows.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Tableau'
$target = Join-Path $dir 'tableau.exe'
Get-Process tableau -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $target } | ForEach-Object {
    Stop-Process -Id $_.Id
    Wait-Process -Id $_.Id -Timeout 10 -ErrorAction SilentlyContinue
}
New-Item -ItemType Directory -Force $dir | Out-Null
# Windows (ou l'antivirus) peut garder l'ancien fichier ouvert un instant après l'arrêt.
for ($try = 1; ; $try++) {
    try { Copy-Item $Exe $target -Force; break } catch { if ($try -ge 20) { throw }; Start-Sleep -Milliseconds 500 }
}
$link = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'Tableau.lnk'))
$link.TargetPath = $target
$link.WorkingDirectory = $dir
# Windows garde les icônes en cache par nom de fichier : un nom lié au contenu force la mise à jour.
$ico = Join-Path $PSScriptRoot 'assets\tableau.ico'
$icon = Join-Path $dir ('tableau-' + (Get-FileHash $ico).Hash.Substring(0, 8) + '.ico')
Get-ChildItem $dir -Filter 'tableau-*.ico' | Where-Object { $_.FullName -ne $icon } | Remove-Item
Copy-Item $ico $icon -Force
$link.IconLocation = "$icon,0"
$link.Save()
Add-Type -Namespace Win -Name Shell -MemberDefinition '[DllImport("shell32.dll")] public static extern void SHChangeNotify(int e, uint f, IntPtr a, IntPtr b);'
[Win.Shell]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
Start-Process $target
Start-Sleep 4
$p = Get-Process tableau | Where-Object { $_.Path -eq $target }
"INSTALLE pid=$($p.Id) $target"
"DEMARRAGE " + (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run').Tableau
"DONNEES " + (Test-Path (Join-Path $env:APPDATA 'Tableau\tableau.json'))
