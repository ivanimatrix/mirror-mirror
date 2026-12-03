#!/usr/bin/env bash
# Mirror Mirror — instalador sencillo para Linux
# Uso: sudo ./install.sh [--prefix=/usr/local] [--uninstall]
#   --prefix  Directorio base (default: /usr/local)
#   --uninstall  Desinstala en lugar de instalar

set -euo pipefail

PREFIX="/usr/local"
UNINSTALL=false

for arg in "$@"; do
    case "$arg" in
        --prefix=*) PREFIX="${arg#*=}" ;;
        --uninstall) UNINSTALL=true ;;
        -h|--help)
            echo "Uso: $0 [--prefix=/usr/local] [--uninstall]"
            exit 0
            ;;
        *) echo "Opción desconocida: $arg" >&2; exit 1 ;;
    esac
done

BIN_NAME="mirror-mirror"
BIN_PATH="target/release/$BIN_NAME"
DESKTOP_FILE="mirror-mirror.desktop"
ICON_SIZES=(16 32 48 64 128 256 512)

if [[ ! -f "$BIN_PATH" ]]; then
    echo "No se encuentra $BIN_PATH. Ejecuta 'cargo build --release' primero." >&2
    exit 1
fi

if [[ ! -f "$DESKTOP_FILE" ]]; then
    echo "No se encuentra $DESKTOP_FILE en el directorio actual." >&2
    exit 1
fi

install_dir() {
    install -d -m 755 "$1"
}

install_file() {
    install -D -m "$2" "$1" "$3"
}

uninstall_file() {
    rm -f "$1"
}

if $UNINSTALL; then
    echo "Desinstalando Mirror Mirror de $PREFIX..."

    uninstall_file "$PREFIX/bin/$BIN_NAME"
    uninstall_file "$PREFIX/share/applications/$DESKTOP_FILE"

    for size in "${ICON_SIZES[@]}"; do
        uninstall_file "$PREFIX/share/icons/hicolor/${size}x${size}/apps/$BIN_NAME.png"
    done
    uninstall_file "$PREFIX/share/icons/hicolor/scalable/apps/$BIN_NAME.svg"

    # Actualizar cachés
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
    fi

    echo "Desinstalación completada."
    exit 0
fi

echo "Instalando Mirror Mirror en $PREFIX..."

# Binario
install_dir "$PREFIX/bin"
install_file "$BIN_PATH" 755 "$PREFIX/bin/$BIN_NAME"

# .desktop
install_dir "$PREFIX/share/applications"
# Ajustar la línea Exec si el prefix no es /usr/local
if [[ "$PREFIX" != "/usr/local" && "$PREFIX" != "/usr" ]]; then
    sed "s|^Exec=.*|Exec=$PREFIX/bin/$BIN_NAME|" "$DESKTOP_FILE" \
        > "$PREFIX/share/applications/$DESKTOP_FILE"
else
    install_file "$DESKTOP_FILE" 644 "$PREFIX/share/applications/$DESKTOP_FILE"
fi

# Iconos PNG
for size in "${ICON_SIZES[@]}"; do
    png="assets/icon-${size}.png"
    if [[ -f "$png" ]]; then
        install_dir "$PREFIX/share/icons/hicolor/${size}x${size}/apps"
        install_file "$png" 644 "$PREFIX/share/icons/hicolor/${size}x${size}/apps/$BIN_NAME.png"
    fi
done

# Icono SVG escalable
if [[ -f "assets/icon.svg" ]]; then
    install_dir "$PREFIX/share/icons/hicolor/scalable/apps"
    install_file "assets/icon.svg" 644 "$PREFIX/share/icons/hicolor/scalable/apps/$BIN_NAME.svg"
fi

# Actualizar cachés
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
fi

echo "Instalación completada. Ejecuta 'mirror-mirror' desde el menú o terminal."