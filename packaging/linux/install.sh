#!/usr/bin/env bash
# Instala Cotejo para el usuario actual (sin sudo). Para otra ubicación: PREFIX=/usr/local sudo ./install.sh
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"

install -Dm755 "$DIR/cotejo" "$PREFIX/bin/cotejo"
mkdir -p "$PREFIX/share/applications"
sed "s|^Exec=.*|Exec=$PREFIX/bin/cotejo|" "$DIR/cotejo.desktop" > "$PREFIX/share/applications/cotejo.desktop"

echo "Cotejo instalado en $PREFIX/bin/cotejo"
case ":$PATH:" in
  *":$PREFIX/bin:"*) ;;
  *) echo "Aviso: $PREFIX/bin no está en tu PATH; ábrelo desde el menú de aplicaciones o añade esa carpeta al PATH." ;;
esac
