#!/usr/bin/env bash
# Mirror Mirror — instalador sencillo para Linux.
#
# Uso:
#   ./install.sh                 Instala en ~/.local (sin sudo)
#   sudo ./install.sh            Instala en /usr/local (sistema)
#   PREFIX=~/.local ./install.sh
#   ./install.sh --prefix=/usr/local
#   ./install.sh --uninstall
#
# Funciona tanto desde el tarball de release como desde el repositorio.

set -euo pipefail

if [[ -n "${PREFIX:-}" ]]; then
    BASE_PREFIX="$PREFIX"
elif [[ "$(id -u)" -eq 0 ]]; then
    BASE_PREFIX="/usr/local"
else
    BASE_PREFIX="$HOME/.local"
fi

PREFIX_DIR="$BASE_PREFIX"
UNINSTALL=false
BIN_NAME="mirror-mirror"
DESKTOP_FILE="mirror-mirror.desktop"
ICON_SIZES=(16 32 48 64 128 256 512)

for arg in "$@"; do
    case "$arg" in
        --prefix=*) PREFIX_DIR="${arg#*=}" ;;
        --uninstall) UNINSTALL=true ;;
        -h|--help)
            echo "Uso: $0 [--prefix=RUTA] [--uninstall]"
            echo "  Sin --prefix instala en ~/.local (o /usr/local si se ejecuta con sudo)."
            exit 0
            ;;
        *) echo "Opción desconocida: $arg" >&2; exit 1 ;;
    esac
done

# El tarball de release trae el binario en la raíz; el repositorio lo tiene
# compilado en target/release.
BIN_PATH=""
for candidate in \
    "target/release/$BIN_NAME" \
    "$BIN_NAME" \
    "mirror-mirror-linux-x86_64"; do
    if [[ -f "$candidate" ]]; then
        BIN_PATH="$candidate"
        break
    fi
done

if [[ ! -f "$DESKTOP_FILE" ]]; then
    echo "No se encuentra $DESKTOP_FILE en el directorio actual." >&2
    echo "Extrae el .tar.gz de la release y ejecuta ./install.sh dentro de la carpeta." >&2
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

refresh_caches() {
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$PREFIX_DIR/share/icons/hicolor" 2>/dev/null || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$PREFIX_DIR/share/applications" 2>/dev/null || true
    fi
}

if $UNINSTALL; then
    echo "Desinstalando Mirror Mirror de $PREFIX_DIR..."

    uninstall_file "$PREFIX_DIR/bin/$BIN_NAME"
    uninstall_file "$PREFIX_DIR/share/applications/$DESKTOP_FILE"

    for size in "${ICON_SIZES[@]}"; do
        uninstall_file "$PREFIX_DIR/share/icons/hicolor/${size}x${size}/apps/$BIN_NAME.png"
    done
    uninstall_file "$PREFIX_DIR/share/icons/hicolor/scalable/apps/$BIN_NAME.svg"

    refresh_caches
    echo "Desinstalación completada."
    exit 0
fi

if [[ -z "$BIN_PATH" ]]; then
    echo "No se encuentra el binario $BIN_NAME." >&2
    echo "Extrae el .tar.gz de la release y ejecuta ./install.sh dentro de la carpeta." >&2
    exit 1
fi

# Fallback si se copia el binario sin permiso de ejecución: `install` copia
# igualmente y fuerza el modo 755 en el destino.
echo "Instalando Mirror Mirror en $PREFIX_DIR..."

install_dir "$PREFIX_DIR/bin"
install_file "$BIN_PATH" 755 "$PREFIX_DIR/bin/$BIN_NAME"

install_dir "$PREFIX_DIR/share/applications"
sed "s|^Exec=.*|Exec=$PREFIX_DIR/bin/$BIN_NAME|" "$DESKTOP_FILE" \
    > "$PREFIX_DIR/share/applications/$DESKTOP_FILE"
chmod 644 "$PREFIX_DIR/share/applications/$DESKTOP_FILE"

for size in "${ICON_SIZES[@]}"; do
    png="assets/icon-${size}.png"
    if [[ -f "$png" ]]; then
        install_dir "$PREFIX_DIR/share/icons/hicolor/${size}x${size}/apps"
        install_file "$png" 644 "$PREFIX_DIR/share/icons/hicolor/${size}x${size}/apps/$BIN_NAME.png"
    fi
done

if [[ -f "assets/icon.svg" ]]; then
    install_dir "$PREFIX_DIR/share/icons/hicolor/scalable/apps"
    install_file "assets/icon.svg" 644 "$PREFIX_DIR/share/icons/hicolor/scalable/apps/$BIN_NAME.svg"
fi

refresh_caches

echo "Instalación completada."
echo "  Binario: $PREFIX_DIR/bin/$BIN_NAME"
echo "  Menú:    $PREFIX_DIR/share/applications/$DESKTOP_FILE"
case ":$PATH:" in
    *":$PREFIX_DIR/bin:"*) echo "Abre «Mirror Mirror» desde el menú o ejecuta: $BIN_NAME" ;;
    *) echo "Añade $PREFIX_DIR/bin al PATH o ejecuta: $PREFIX_DIR/bin/$BIN_NAME" ;;
esac
