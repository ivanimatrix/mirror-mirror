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
    echo "Para crear un .dmg instalable:"
    echo "  hdiutil create -volname \"Mirror Mirror\" -srcfolder \"$APP_PATH\" -ov -format UDZO \"MirrorMirror-0.1.0-macos.dmg\""
    echo ""
    echo "Para firmar y notarizar (requiere cuenta de desarrollador Apple):"
    echo "  codesign --deep --force --verify --verbose --sign \"Developer ID Application: Tu Nombre\" \"$APP_PATH\""
    echo "  xcrun notarytool submit \"MirrorMirror-0.1.0-macos.dmg\" --apple-id \"tu@email.com\" --team-id \"TEAMID\" --wait"
    echo "  xcrun stapler staple \"$APP_PATH\""
else
    echo "Error: no se generó el .app" >&2
    exit 1
fi