<# 
Mirror Mirror - Build Windows Installer
Requiere: Inno Setup 6+ (https://jrsoftware.org/isinfo.php)
Ejecuta en PowerShell desde la raíz del repo.
#>

param(
    [string]$InnoSetupPath = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
)

$ErrorActionPreference = "Stop"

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

Write-Host "Creando instalador..." -ForegroundColor Green
& $InnoSetupPath "packaging\windows\Installer.iss"

$output = "target\release\installer\MirrorMirror-0.1.0-windows-setup.exe"
if (Test-Path $output) {
    Write-Host ""
    Write-Host "✅ Instalador creado: $output" -ForegroundColor Green
    Write-Host ""
    Write-Host "Para firmar (requiere certificado):"
    Write-Host "  signtool sign /f cert.pfx /p password /tr http://timestamp.digicert.com /td sha256 /fd sha256 $output"
} else {
    Write-Error "No se generó el instalador"
    exit 1
}