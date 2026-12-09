# Firma Authenticode de ejecutables e instaladores de Windows.
#
# Requiere un certificado de firma de código (OV/EV) en formato PFX. En CI se
# pasa en base64 para no guardar el archivo en el repositorio:
#   WINDOWS_CERT_PFX_BASE64
#   WINDOWS_CERT_PASSWORD
# También se puede usar WINDOWS_CERT_PFX_PATH en local.
#
# Uso:
#   .\packaging\windows\sign_artifacts.ps1 -Paths target\release
#   .\packaging\windows\sign_artifacts.ps1 -Paths dist
#   .\packaging\windows\sign_artifacts.ps1 -Paths dist -TimestampUrl "http://timestamp.digicert.com"

#Requires -Version 5.1
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string[]] $Paths,

    [string] $TimestampUrl = ""
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($TimestampUrl)) {
    if (-not [string]::IsNullOrWhiteSpace($env:WINDOWS_TIMESTAMP_URL)) {
        $TimestampUrl = $env:WINDOWS_TIMESTAMP_URL
    } else {
        $TimestampUrl = "http://timestamp.digicert.com"
    }
}

function Find-SignTool {
    $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($null -ne $command) {
        return $command.Source
    }

    $roots = @()
    if (-not [string]::IsNullOrWhiteSpace($env:ProgramFiles)) {
        $roots += $env:ProgramFiles
    }
    if (-not [string]::IsNullOrWhiteSpace(${env:ProgramFiles(x86)})) {
        $roots += ${env:ProgramFiles(x86)}
    }

    foreach ($root in $roots) {
        $pattern = Join-Path $root "Windows Kits\10\bin\*\x64\signtool.exe"
        $found = Get-ChildItem -Path $pattern -File -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($null -ne $found) {
            return $found.FullName
        }
    }

    throw "No se encontró signtool.exe. Instala el Windows SDK o añade signtool al PATH."
}

$signTool = Find-SignTool
$password = $env:WINDOWS_CERT_PASSWORD
if ([string]::IsNullOrEmpty($password)) {
    throw "Falta WINDOWS_CERT_PASSWORD: el certificado PFX debe estar protegido con contraseña."
}

$temporaryPfx = $null
try {
    $pfx = $env:WINDOWS_CERT_PFX_PATH
    if ([string]::IsNullOrWhiteSpace($pfx)) {
        if ([string]::IsNullOrWhiteSpace($env:WINDOWS_CERT_PFX_BASE64)) {
            throw "Falta WINDOWS_CERT_PFX_BASE64 o WINDOWS_CERT_PFX_PATH con el certificado de firma."
        }
        $tempDirectory = if (-not [string]::IsNullOrWhiteSpace($env:RUNNER_TEMP)) {
            $env:RUNNER_TEMP
        } else {
            [IO.Path]::GetTempPath()
        }
        $temporaryPfx = Join-Path $tempDirectory ("mirror-mirror-sign-{0}.pfx" -f [Guid]::NewGuid())
        $base64 = $env:WINDOWS_CERT_PFX_BASE64 -replace '\s', ''
        $pfxBytes = [Convert]::FromBase64String($base64)
        [IO.File]::WriteAllBytes($temporaryPfx, $pfxBytes)
        $pfx = $temporaryPfx
    }

    if (-not (Test-Path -LiteralPath $pfx -PathType Leaf)) {
        throw "No se encontró el certificado PFX en '$pfx'."
    }

    $extensions = @(".exe", ".msi", ".dll", ".sys")
    $files = @()
    foreach ($path in $Paths) {
        if (Test-Path -LiteralPath $path -PathType Container) {
            $files += Get-ChildItem -LiteralPath $path -Recurse -File |
                Where-Object { $extensions -contains $_.Extension.ToLowerInvariant() }
        } elseif (Test-Path -LiteralPath $path -PathType Leaf) {
            $files += Get-Item -LiteralPath $path
        } else {
            throw "No existe la ruta a firmar: '$path'."
        }
    }

    $files = @($files | Sort-Object FullName -Unique)
    if ($files.Count -eq 0) {
        throw "No hay ejecutables, MSI o DLL para firmar en: $($Paths -join ', ')."
    }

    foreach ($file in $files) {
        Write-Host "Firmando: $($file.FullName)"
        & $signTool sign /fd sha256 /td sha256 /tr $TimestampUrl /f $pfx /p $password $file.FullName
        if ($LASTEXITCODE -ne 0) {
            throw "signtool sign falló para '$($file.FullName)' (código $LASTEXITCODE)."
        }

        & $signTool verify /pa /v $file.FullName
        if ($LASTEXITCODE -ne 0) {
            throw "signtool verify falló para '$($file.FullName)' (código $LASTEXITCODE)."
        }
    }

    Write-Host "Firma y verificación completadas: $($files.Count) archivo(s)." -ForegroundColor Green
} finally {
    if ($null -ne $temporaryPfx -and (Test-Path -LiteralPath $temporaryPfx)) {
        Remove-Item -LiteralPath $temporaryPfx -Force
    }
}
