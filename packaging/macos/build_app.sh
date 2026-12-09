#!/usr/bin/env bash
# Genera MirrorMirror.app para macOS
# Requiere: cargo-bundle (cargo install cargo-bundle)
# Y el icono .icns generado con: iconutil -c icns assets/icon.iconset -o assets/mirror-mirror.icns

set -euo pipefail

# Verificar icono .icns
ICNS="assets/mirror-mirror.icns"
if [[ ! -f "$ICNS" ]]; then
    echo "Generando $ICNS desde icon.iconset..."
    if [[ -d "assets/icon.iconset" ]]; then
        iconutil -c icns assets/icon.iconset -o "$ICNS"
    else
        echo "Error: no existe assets/icon.iconset ni $ICNS" >&2
        exit 1
    fi
fi

# Verificar cargo-bundle
if ! command -v cargo-bundle >/dev/null 2>&1; then
    echo "Instalando cargo-bundle..."
    cargo install cargo-bundle
fi

# Compilar y empaquetar
echo "Compilando release..."
cargo build --release --locked

echo "Creando .app bundle..."
cargo bundle --release --format app

APP_PATH="target/release/bundle/macos/MirrorMirror.app"
if [[ -d "$APP_PATH" ]]; then
    echo ""
    echo "✅ Bundle creado en: $APP_PATH"
    echo ""
    echo "Para firmar, notarizar y crear el .dmg (requiere Developer ID):"
    echo "  packaging/macos/sign_and_notarize.sh \\"
    echo "    \"$APP_PATH\" \"MirrorMirror-0.1.0-macos.dmg\" \"target/release/mirror-mirror\""
else
    echo "Error: no se generó el .app" >&2
    exit 1
fi