# Mirror Mirror — Guía de empaquetado e instalación

Este documento describe cómo generar instaladores nativos para Linux, macOS y Windows.

---

## Estructura de assets de iconos

```
assets/
├── icon.svg                    # Vectorial original (128×128 viewBox)
├── icon-16.png  … icon-512.png # PNGs multi-resolución
├── icon.ico                    # Windows multi-res (16–256)
├── icon.iconset/               # macOS iconset (para iconutil)
└── mirror-mirror.icns          # macOS .icns (generado con iconutil)
```

**Generar `.icns` en macOS:**
```bash
iconutil -c icns assets/icon.iconset -o assets/mirror-mirror.icns
```

---

## Linux

### 1. Instalador simple (`install.sh`)
En la release, el tarball `mirror-mirror-<versión>-linux-x86_64.tar.gz` ya incluye el binario, `install.sh`, el `.desktop` y los iconos:

```bash
tar xzf mirror-mirror-<versión>-linux-x86_64.tar.gz
cd mirror-mirror-<versión>-linux-x86_64
./install.sh                 # ~/.local, sin sudo
sudo ./install.sh            # /usr/local, para todos los usuarios
./install.sh --prefix=/ruta
./install.sh --uninstall
```
- Copia el binario a `$PREFIX/bin/mirror-mirror` con permiso 755.
- Instala `.desktop` en `$PREFIX/share/applications/` con `Exec` absoluto.
- Instala iconos en `$PREFIX/share/icons/hicolor/<size>/apps/`.
- Actualiza cachés (`gtk-update-icon-cache`, `update-desktop-database`).

### 2. Paquete Debian/Ubuntu (`.deb`)
La release publica un `.deb` precompilado:

```bash
sudo apt install ./mirror-mirror-linux-x86_64.deb
```

También se puede generar desde el repositorio:

```bash
cd packaging/debian
dpkg-buildpackage -us -uc -b
# Genera ../mirror-mirror_0.9.5-1_amd64.deb
```
O con `cargo-bundle`:
```bash
cargo install cargo-bundle
cargo bundle --release --format deb
```

### 3. Arch Linux (PKGBUILD)
```bash
cd packaging/arch
makepkg -si
```

### 4. Flatpak
```bash
flatpak-builder build-dir packaging/flatpak/org.mirror_mirror.MirrorMirror.yml
# O publicar en Flathub
```

### 5. AppImage (via cargo-bundle)
```bash
cargo bundle --release --format appimage
```
La release también publica `mirror-mirror-linux-x86_64.AppImage`. Al descargarlo
hay que darle permiso de ejecución. Si falla por FUSE:

```bash
chmod +x mirror-mirror-linux-x86_64.AppImage
APPIMAGE_EXTRACT_AND_RUN=1 ./mirror-mirror-linux-x86_64.AppImage
```

---

## macOS

### Generar `.app` bundle
```bash
cd packaging/macos
./build_app.sh
```
Requiere:
- `cargo-bundle` (`cargo install cargo-bundle`)
- `assets/mirror-mirror.icns` (generar con `iconutil`)

### Crear DMG instalable
```bash
hdiutil create -volname "Mirror Mirror" \
  -srcfolder "target/release/bundle/macos/MirrorMirror.app" \
  -ov -format UDZO "MirrorMirror-0.9.5-macos.dmg"
```

### Firmar y notarizar (requiere Apple Developer Program)
El script firma el binario portable, firma el `.app` con *hardened runtime*,
notariza el `.app`, crea el `.dmg`, lo firma, lo notariza y engrapa el ticket:

```bash
export APPLE_CERTIFICATE_P12_BASE64="$(base64 -w0 DeveloperID.p12)"
export APPLE_CERTIFICATE_PASSWORD="contraseña-del-p12"
export APPLE_TEAM_ID="TEAMID"
export APPLE_ID="tu@email.com"
export APPLE_APP_SPECIFIC_PASSWORD="xxxx-xxxx-xxxx-xxxx"

packaging/macos/sign_and_notarize.sh \
  "target/release/bundle/macos/MirrorMirror.app" \
  "MirrorMirror-0.9.5-macos.dmg" \
  "target/release/mirror-mirror"
```

También se puede usar una clave de App Store Connect en lugar del Apple ID:
`APPLE_NOTARY_KEY_BASE64`, `APPLE_NOTARY_KEY_ID` y `APPLE_NOTARY_ISSUER`.

Sin firma ni notarización, macOS muestra el aviso de que la app es de un
desarrollador no identificado y Gatekeeper puede bloquear su apertura.

---

## Windows

### 1. Instalador Inno Setup (`.exe`)
```powershell
# En PowerShell desde la raíz
.\packaging\windows\build_installer.ps1
```
Requiere Inno Setup 6+ instalado.

### 2. Instalador MSI (via cargo-bundle)
```bash
cargo install cargo-bundle
cargo bundle --release --format msi
```

### 3. Portable (solo binario)
El binario `target/release/mirror-mirror.exe` es standalone (runtime C estático).

### Firmar el instalador/ejecutable
Requiere un certificado de firma de código (OV/EV) en formato PFX:

```powershell
$env:WINDOWS_CERT_PFX_PATH = "C:\ruta\certificado.pfx"
$env:WINDOWS_CERT_PASSWORD = "contraseña"
.\packaging\windows\sign_artifacts.ps1 -Paths target\release, target\release\installer
```

El script firma con Authenticode (SHA-256 y sello de tiempo RFC 3161) y
verifica cada `.exe`, `.msi` y `.dll`. Sin esta firma, Windows SmartScreen
muestra “Editor desconocido” y puede impedir la instalación.

---

## CI/CD — GitHub Actions

### Integración continua (`.github/workflows/ci.yml`)

En cada push a `main`/`master` y en Pull Requests:

1. `cargo fmt --all --check`.
2. `cargo check --locked`, `cargo test --locked` y
   `cargo clippy --locked --all-targets -- -D warnings` en Linux, Windows y
   macOS.
3. Job independiente de integración SQL con PostgreSQL 16, MySQL 8 y
   MariaDB 10.11.
4. Job adicional con MySQL 5.7 para las versiones antiguas declaradas
   compatibles.

Las comprobaciones básicas no dependen de servicios externos. Los tests SQL
usan `MIRROR_TEST_PG_URL`, `MIRROR_TEST_MYSQL_URL` y
`MIRROR_TEST_MARIADB_URL`, y se omiten si no existen.

### Release (`.github/workflows/release.yml`)

Al pushear una etiqueta `v*`:
1. Compila en **Linux (x86_64)**, **macOS (universal)** y **Windows (x64)**
2. Ejecuta tests
3. Genera artefactos:
   - Linux: binario, `.AppImage`, `.deb`
   - macOS: binario universal, `.dmg`, `.zip` del `.app`
   - Windows: `.exe`, instalador Inno Setup
   - Si existen credenciales de firma, los binarios e instaladores se firman y notarizan automáticamente.
4. Con una clave GPG configurada, firma `SHA256SUMS` y cada artefacto (`.asc`). Sin clave, genera `SHA256SUMS` sin firma.
5. Crea **GitHub Release** automática con todos los archivos

### Artefactos por plataforma

| Plataforma | Archivos generados |
|------------|-------------------|
| Linux | `mirror-mirror-<versión>-linux-x86_64.tar.gz`, `mirror-mirror-linux-x86_64`, `.AppImage`, `.deb` |
| macOS | `mirror-mirror-macos-universal`, `MirrorMirror-macos-universal.dmg`, `MirrorMirror-macos-universal.zip` |
| Windows | `mirror-mirror-windows-x64.exe`, `MirrorMirror-<versión>-windows-setup.exe` |
| Con firma GPG | `SHA256SUMS`, `SHA256SUMS.asc`, `<archivo>.asc`, `mirror-mirror-signing-key.asc` |
| Sin firma GPG | `SHA256SUMS`, `UNSIGNED_BUILD.txt` |

---

## Firma de los paquetes

La firma es automática cuando están configurados los secrets correspondientes.
Si faltan, la release se compila igualmente, publica `UNSIGNED_BUILD.txt` y
genera `SHA256SUMS` sin firmas. Windows mostrará «editor desconocido» y macOS
puede pedir abrir la aplicación manualmente la primera vez.

### Secrets de GitHub Actions

| Secret | Plataforma | Contenido |
|--------|------------|-----------|
| `WINDOWS_CERT_PFX_BASE64` | Windows | certificado PFX en base64 |
| `WINDOWS_CERT_PASSWORD` | Windows | contraseña del PFX |
| `APPLE_CERTIFICATE_P12_BASE64` | macOS | certificado Developer ID Application `.p12` en base64 |
| `APPLE_CERTIFICATE_PASSWORD` | macOS | contraseña del `.p12` |
| `APPLE_SIGNING_IDENTITY` | macOS | opcional; identidad exacta si hay varias |
| `APPLE_TEAM_ID` | macOS | Team ID de Apple Developer |
| `APPLE_ID` | macOS | Apple ID para notarización |
| `APPLE_APP_SPECIFIC_PASSWORD` | macOS | contraseña específica de app |
| `APPLE_NOTARY_KEY_BASE64` | macOS | alternativa: clave `.p8` de App Store Connect |
| `APPLE_NOTARY_KEY_ID` | macOS | id de la clave de App Store Connect |
| `APPLE_NOTARY_ISSUER` | macOS | issuer de App Store Connect |
| `LINUX_GPG_PRIVATE_KEY_BASE64` | Linux | clave privada GPG blindada exportada en ASCII y codificada en base64 |
| `LINUX_GPG_PASSPHRASE` | Linux | contraseña de la clave GPG, si tiene |
| `LINUX_GPG_KEY_ID` | Linux | opcional; clave a usar si hay varias |

Generar los valores en local:

```bash
base64 -w0 certificado-windows.pfx
base64 -w0 DeveloperID.p12
base64 -w0 AuthKey_XXXXXXXXXX.p8
gpg --armor --export-secret-keys TU_KEY_ID | base64 -w0
```

En PowerShell: `[Convert]::ToBase64String([IO.File]::ReadAllBytes("certificado.pfx"))`.

### Verificación

```bash
# Linux (descarga del release)
gpg --import mirror-mirror-signing-key.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS

# macOS
codesign --verify --deep --strict --verbose=2 "Mirror Mirror.app"
xcrun stapler validate MirrorMirror-macos-universal.dmg
spctl --assess --type execute --verbose=4 "Mirror Mirror.app"

# Windows
signtool verify /pa /v mirror-mirror-windows-x64.exe
signtool verify /pa /v MirrorMirror-<versión>-windows-setup.exe
```

> En Linux no existe una firma exigida por `dpkg` al instalar un `.deb` local.
> La release publica `SHA256SUMS.asc` y una firma `.asc` por archivo. Si más
> adelante se publica un repositorio APT, su archivo `Release`/`InRelease`
> también debe firmarse con la misma clave GPG.

---

## Checklist para release

- [ ] Actualizar versión en `Cargo.toml`
- [ ] Actualizar `packaging/arch/PKGBUILD` (pkgver, sha256sums)
- [ ] Actualizar `packaging/debian/changelog`
- [ ] Generar `assets/mirror-mirror.icns` en macOS
- [ ] (Opcional) Configurar los secrets de firma en GitHub Actions
- [ ] Tag: `git tag v0.9.5 && git push origin v0.9.5`
- [ ] Verificar GitHub Actions y que las firmas se validen
- [ ] Probar instaladores en VMs limpias
- [ ] Probar una actualización desde la versión anterior y comprobar el icono en Linux (`share/icons` y `.desktop`), macOS (`.app`) y Windows (`icon.ico` y accesos directos)
- [ ] Publicar en Flathub, AUR, Homebrew, Chocolatey, Scoop, Winget

---

## Dependencias de sistema en tiempo de ejecución

| Plataforma | Requisitos |
|------------|------------|
| Linux | GTK 3, OpenSSL 3, libssh2, D-Bus y un servicio de llavero (GNOME Keyring / KWallet / secret-service) |
| macOS | 10.15+ (Catalina); llavero del sistema |
| Windows | Windows 10/11 x64, sin VC++ Redist; Administrador de credenciales |

SQLite se compila incluido (`sqlite-bundled`). PostgreSQL y MySQL/MariaDB se
conectan por red y no requieren bibliotecas cliente adicionales.

## Compilar y probar desde el código

Requisitos de compilación: **Rust 1.88+** y las dependencias de sistema de la
tabla anterior. En Debian/Ubuntu:

```bash
sudo apt install build-essential cmake pkg-config libssl-dev libssh2-1-dev \
  libgtk-3-dev libdbus-1-dev
cargo build --release --locked
cargo test --locked
```

Mediciones reproducibles: `docs/PERFORMANCE.md`.

---

## Archivos del repo relacionados

```
.
├── assets/
│   ├── icon.svg
│   ├── icon-16.png ... icon-512.png
│   ├── icon.ico
│   ├── icon.iconset/
│   └── mirror-mirror.icns        # ← generar en macOS
├── mirror-mirror.desktop          # ← Linux .desktop
├── install.sh                     # ← instalador Linux simple
├── packaging/
│   ├── debian/                    # .deb (control, rules, install, changelog)
│   ├── arch/                      # PKGBUILD
│   ├── flatpak/                   # org.mirror_mirror.MirrorMirror.yml
│   ├── linux/sign_release.sh      # firma GPG de artefactos
│   ├── macos/                     # build_app.sh, sign_and_notarize.sh
│   └── windows/                   # Installer.iss, build_installer.ps1, sign_artifacts.ps1
├── .github/workflows/release.yml  # CI/CD multiplataforma
├── Cargo.toml                     # metadata.bundle para cargo-bundle
└── LICENSE
```