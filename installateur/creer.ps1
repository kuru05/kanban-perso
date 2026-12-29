# Compile Tableau et crée l'assistant d'installation dans installateur\sortie.
# Demande Rust, les Build Tools C++ et Inno Setup (winget install -e --id JRSoftware.InnoSetup).
param([string]$Exe, [string]$Nom = 'Tableau')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (-not $Exe) {
    Push-Location $root
    try { cargo build --release --locked } finally { Pop-Location }
    if ($LASTEXITCODE) { throw 'La compilation a échoué.' }
    $Exe = Join-Path $root 'target\release\tableau.exe'
}
$version = [regex]::Match((Get-Content (Join-Path $root 'Cargo.toml') -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
$iscc = "$env:LOCALAPPDATA\Programs", ${env:ProgramFiles(x86)}, $env:ProgramFiles |
    ForEach-Object { Join-Path $_ 'Inno Setup 6\ISCC.exe' } | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 est introuvable.' }
& $iscc /Qp "/DVersion=$version" "/DExe=$((Resolve-Path $Exe).Path)" "/DNom=$Nom" (Join-Path $PSScriptRoot 'tableau.iss')
if ($LASTEXITCODE) { throw "La création de l'assistant a échoué." }
Get-Item (Join-Path $PSScriptRoot "sortie\$Nom-Installation.exe") | Select-Object FullName, Length
