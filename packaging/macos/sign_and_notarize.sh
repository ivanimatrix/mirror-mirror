#!/usr/bin/env bash
# Firma Developer ID, notariza y engrapa un .app de macOS y su .dmg.
#
# Requiere una cuenta de Apple Developer Program y un certificado
# "Developer ID Application" exportado como .p12.
#
# Variables obligatorias:
#   APPLE_CERTIFICATE_P12_BASE64   certificado .p12 en base64
#   APPLE_CERTIFICATE_PASSWORD     contraseña del .p12
#
# Notarización, una de estas dos opciones:
#   A) Apple ID:
#      APPLE_ID, APPLE_TEAM_ID, APPLE_APP_SPECIFIC_PASSWORD
#   B) App Store Connect API key:
#      APPLE_NOTARY_KEY_BASE64 (.p8), APPLE_NOTARY_KEY_ID, APPLE_NOTARY_ISSUER
#
# Opcional:
#   APPLE_SIGNING_IDENTITY  identidad exacta, si hay varias en el llavero
#
# Uso:
#   packaging/macos/sign_and_notarize.sh "Mirror Mirror.app" "MirrorMirror-macos-universal.dmg" [binario-portable]
#
# El script firma el binario portable (si se indica), firma el .app, lo
# notariza, crea el .dmg, lo firma y lo notariza. Si falta cualquier
# credencial termina con error: nunca publica paquetes sin firmar.

set -euo pipefail

APP="${1:-}"
DMG="${2:-}"
PORTABLE="${3:-}"

if [[ -z "$APP" || -z "$DMG" ]]; then
    echo "Uso: $0 <ruta.app> <ruta.dmg> [binario-portable]" >&2
    exit 2
fi
if [[ ! -d "$APP" ]]; then
    echo "No existe el bundle .app: $APP" >&2
    exit 2
fi

require() {
    local name="$1"
    if [[ -z "${!name:-}" ]]; then
        echo "Falta la variable de firma: $name" >&2
        exit 2
    fi
}

require APPLE_CERTIFICATE_P12_BASE64
require APPLE_CERTIFICATE_PASSWORD

WORK="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/mirror-mirror-macos-sign.XXXXXX")"
KEYCHAIN="$WORK/signing.keychain-db"
KEYCHAIN_PASSWORD="${APPLE_KEYCHAIN_PASSWORD:-$(openssl rand -hex 24)}"
P12="$WORK/certificate.p12"
KEYCHAIN_CREATED=false

cleanup() {
    if [[ "$KEYCHAIN_CREATED" == true ]]; then
        security delete-keychain "$KEYCHAIN" >/dev/null 2>&1 || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

if base64 -D </dev/null >/dev/null 2>&1; then
    B64_DECODE="-D"
else
    B64_DECODE="-d"
fi

printf '%s' "$APPLE_CERTIFICATE_P12_BASE64" | base64 "$B64_DECODE" > "$P12"

echo "Creando llavero temporal e importando el certificado..."
security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"
KEYCHAIN_CREATED=true
security set-keychain-settings -lut 21600 "$KEYCHAIN"
security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"
security import "$P12" -k "$KEYCHAIN" -P "$APPLE_CERTIFICATE_PASSWORD" \
    -T /usr/bin/codesign -T /usr/bin/security >/dev/null

# Permitir que codesign use la clave sin pedir autorización interactiva.
security set-key-partition-list \
    -S apple-tool:,apple:,codesign: -s -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN" >/dev/null

# Añadir el llavero temporal a la lista de búsqueda del usuario.
EXISTING_KEYCHAINS=()
while IFS= read -r keychain; do
    [[ -n "$keychain" ]] && EXISTING_KEYCHAINS+=("$keychain")
done < <(security list-keychains -d user | sed -e 's/^[[:space:]]*//' -e 's/"//g')
if [[ ${#EXISTING_KEYCHAINS[@]} -gt 0 ]]; then
    security list-keychains -d user -s "$KEYCHAIN" "${EXISTING_KEYCHAINS[@]}"
else
    security list-keychains -d user -s "$KEYCHAIN"
fi

IDENTITY="${APPLE_SIGNING_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
    IDENTITY="$(security find-identity -v -p codesigning "$KEYCHAIN" |
        sed -n 's/.*"\(Developer ID Application:[^"]*\)".*/\1/p' |
        head -n 1)"
fi
if [[ -z "$IDENTITY" ]]; then
    echo "No se encontró una identidad 'Developer ID Application' en el certificado." >&2
    echo "Exporta el certificado de desarrollador de Apple como .p12 e impórtalo en CI." >&2
    exit 2
fi

sign_macho() {
    local path="$1"
    echo "Firmando: $path"
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$path"
    codesign --verify --strict --verbose=2 "$path"
}

echo "Usando identidad: $IDENTITY"
if [[ -n "$PORTABLE" ]]; then
    if [[ ! -f "$PORTABLE" ]]; then
        echo "No existe el binario portable: $PORTABLE" >&2
        exit 2
    fi
    sign_macho "$PORTABLE"
fi

echo "Firmando el bundle .app..."
codesign --force --deep --options runtime --timestamp --sign "$IDENTITY" "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

NOTARY_ARGS=()
if [[ -n "${APPLE_NOTARY_KEY_BASE64:-}" ]]; then
    require APPLE_NOTARY_KEY_ID
    require APPLE_NOTARY_ISSUER
    NOTARY_KEY="$WORK/AuthKey.p8"
    printf '%s' "$APPLE_NOTARY_KEY_BASE64" | base64 "$B64_DECODE" > "$NOTARY_KEY"
    NOTARY_ARGS=(--key "$NOTARY_KEY" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER")
else
    require APPLE_ID
    require APPLE_TEAM_ID
    require APPLE_APP_SPECIFIC_PASSWORD
    NOTARY_ARGS=(--apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD")
fi

notarize_and_staple() {
    local archive="$1"
    local target="$2"
    echo "Enviando a notarización: $archive"
    xcrun notarytool submit "$archive" "${NOTARY_ARGS[@]}" --wait
    echo "Engrapando el ticket en: $target"
    xcrun stapler staple "$target"
    xcrun stapler validate "$target"
}

# 1) Notarizar el .app y dejarlo con el ticket antes de meterlo en el DMG.
APP_ZIP="$WORK/app.zip"
ditto -c -k --keepParent "$APP" "$APP_ZIP"
notarize_and_staple "$APP_ZIP" "$APP"

# 2) Crear el DMG firmado con el .app ya notarizado y engraparlo.
mkdir -p "$(dirname "$DMG")"
rm -f "$DMG"
echo "Creando DMG: $DMG"
hdiutil create -volname "Mirror Mirror" -srcfolder "$APP" -ov -format UDZO "$DMG"
codesign --force --timestamp --sign "$IDENTITY" "$DMG"
codesign --verify --verbose=2 "$DMG"
notarize_and_staple "$DMG" "$DMG"

echo "Firma y notarización completadas." >&2
