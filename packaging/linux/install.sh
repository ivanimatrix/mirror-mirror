#!/usr/bin/env bash
# Instala Mirror Mirror para el usuario actual (sin sudo). Para otra ubicación: PREFIX=/usr/local sudo ./install.sh
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"

install -Dm755 "$DIR/mirror-mirror" "$PREFIX/bin/mirror-mirror"
mkdir -p "$PREFIX/share/applications"
sed "s|^Exec=.*|Exec=$PREFIX/bin/mirror-mirror|" "$DIR/mirror-mirror.desktop" > "$PREFIX/share/applications/mirror-mirror.desktop"

echo "Mirror Mirror instalado en $PREFIX/bin/mirror-mirror"
case ":$PATH:" in
  *":$PREFIX/bin:"*) ;;
  *) echo "Aviso: $PREFIX/bin no está en tu PATH; ábrelo desde el menú de aplicaciones o añade esa carpeta al PATH." ;;
esac