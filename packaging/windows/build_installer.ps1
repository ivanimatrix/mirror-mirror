<#
Mirror Mirror - Build Windows Installer
Requiere: Inno Setup 6+ (https://jrsoftware.org/isinfo.php)
Ejecuta en PowerShell desde la raíz del repo.

La firma Authenticode se hace después con:
  .\packaging\windows\sign_artifacts.ps1 -Paths target\release\installer
#>

param(
    [string]$InnoSetupPath = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($Version)) {
    $match = Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' |
        Select-Object -First 1
    if ($null -eq $match) {
        Write-Error "No se pudo leer la versión de Cargo.toml"
        exit 1
    }
    $Version = $match.Matches[0].Groups[1].Value
}

Write-Host "Compilando release..." -ForegroundColor Green
cargo build --release --locked

$exe = "target\release\mirror-mirror.exe"
if (-not (Test-Path $exe)) {
    Write-Error "No se encuentra $exe"
    exit 1
}

Write-Host "Verificando Inno Setup..." -ForegroundColor Green
if (-not (Test-Path $InnoSetupPath)) {
    Write-Error "Inno Setup no encontrado en $InnoSetupPath"
    Write-Host "Instálalo desde https://jrsoftware.org/isinfo.php" -ForegroundColor Yellow
    exit 1
}

Write-Host "Creando instalador $Version..." -ForegroundColor Green
& $InnoSetupPath "/DMyAppVersion=$Version" "packaging\windows\Installer.iss"
if ($LASTEXITCODE -ne 0) {
    Write-Error "Inno Setup falló con código $LASTEXITCODE"
    exit 1
}

$output = "target\release\installer\MirrorMirror-$Version-windows-setup.exe"
if (Test-Path $output) {
    Write-Host ""
    Write-Host "✅ Instalador creado: $output" -ForegroundColor Green
    Write-Host ""
    Write-Host "Firma el ejecutable y el instalador con:"
    Write-Host "  .\packaging\windows\sign_artifacts.ps1 -Paths target\release, target\release\installer"
} else {
    Write-Error "No se generó el instalador"
    exit 1
}
