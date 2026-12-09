#!/usr/bin/env bash
# Firma GPG del lanzamiento de Linux.
#
# Genera SHA256SUMS y firmas ASCII separadas .asc para todos los archivos del
# directorio de release. Cualquier usuario puede verificar la descarga:
#
#   gpg --import clave-publica.asc
#   gpg --verify SHA256SUMS.asc SHA256SUMS
#   sha256sum -c SHA256SUMS
#
# Variables obligatorias:
#   LINUX_GPG_PRIVATE_KEY_BASE64  clave privada ASCII (exportada con
#                                 `gpg --armor --export-secret-keys`) en base64
#   o LINUX_GPG_PRIVATE_KEY_PATH  ruta local a la clave privada
#
# Opcionales:
#   LINUX_GPG_PASSPHRASE  contraseña de la clave (modo loopback, para CI)
#   LINUX_GPG_KEY_ID      id/email de la clave si hay más de una
#
# Uso:
#   packaging/linux/sign_release.sh release

set -euo pipefail

DIRECTORY="${1:-release}"

if [[ ! -d "$DIRECTORY" ]]; then
    echo "No existe el directorio de release: $DIRECTORY" >&2
    exit 2
fi
if ! command -v gpg >/dev/null 2>&1; then
    echo "gpg no está instalado." >&2
    exit 2
fi

WORK="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/mirror-mirror-gpg.XXXXXX")"
export GNUPGHOME="$WORK/gnupg"
mkdir -p "$GNUPGHOME"
chmod 700 "$GNUPGHOME"

cleanup() {
    rm -rf "$WORK"
}
trap cleanup EXIT

KEY_FILE="$WORK/private-key.asc"
if [[ -n "${LINUX_GPG_PRIVATE_KEY_BASE64:-}" ]]; then
    printf '%s' "$LINUX_GPG_PRIVATE_KEY_BASE64" | base64 -d > "$KEY_FILE"
elif [[ -n "${LINUX_GPG_PRIVATE_KEY_PATH:-}" ]]; then
    KEY_FILE="$LINUX_GPG_PRIVATE_KEY_PATH"
else
    echo "Falta LINUX_GPG_PRIVATE_KEY_BASE64 o LINUX_GPG_PRIVATE_KEY_PATH." >&2
    echo "Sin una clave GPG no se publican artefactos Linux sin firmar." >&2
    exit 2
fi

gpg --batch --import "$KEY_FILE"

KEY_ID="${LINUX_GPG_KEY_ID:-}"
if [[ -z "$KEY_ID" ]]; then
    KEY_ID="$(gpg --batch --list-secret-keys --with-colons |
        awk -F: '$1 == "sec" { print $5; exit }')"
fi
if [[ -z "$KEY_ID" ]]; then
    echo "No se encontró ninguna clave privada GPG para firmar." >&2
    exit 2
fi

SIGN_ARGS=(--batch --yes --local-user "$KEY_ID")
if [[ -n "${LINUX_GPG_PASSPHRASE:-}" ]]; then
    SIGN_ARGS+=(--pinentry-mode loopback --passphrase "$LINUX_GPG_PASSPHRASE")
fi

cd "$DIRECTORY"

# Publicar la clave pública permite verificar las firmas sin buscarla aparte.
gpg --batch --armor --export "$KEY_ID" > mirror-mirror-signing-key.asc

FILES=()
while IFS= read -r -d '' file; do
    FILES+=("$file")
done < <(find . -maxdepth 1 -type f ! -name 'SHA256SUMS' ! -name 'SHA256SUMS.asc' ! -name '*.asc' -print0 | sort -z)

if [[ ${#FILES[@]} -eq 0 ]]; then
    echo "No hay archivos para firmar en '$DIRECTORY'." >&2
    exit 2
fi

echo "Calculando SHA256SUMS..."
sha256sum "${FILES[@]}" > SHA256SUMS

echo "Firmando SHA256SUMS..."
gpg "${SIGN_ARGS[@]}" --armor --detach-sign --output SHA256SUMS.asc SHA256SUMS

echo "Firmando cada artefacto..."
for file in "${FILES[@]}"; do
    gpg "${SIGN_ARGS[@]}" --armor --detach-sign --output "${file}.asc" "$file"
done

echo "Verificando firmas..."
gpg --batch --verify SHA256SUMS.asc SHA256SUMS
for file in "${FILES[@]}"; do
    gpg --batch --verify "${file}.asc" "$file" >/dev/null
done
sha256sum --check --quiet SHA256SUMS

echo "Firma GPG completada para ${#FILES[@]} archivo(s)." >&2
