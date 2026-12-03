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
```bash
# Instala en /usr/local (requiere sudo)
sudo ./install.sh

# O en ~/.local (sin sudo)
PREFIX=~/.local ./install.sh

# Desinstalar
sudo ./install.sh --uninstall
```
- Copia binario a `$PREFIX/bin/mirror-mirror`
- Instala `.desktop` en `$PREFIX/share/applications/`
- Instala iconos en `$PREFIX/share/icons/hicolor/<size>/apps/`
- Actualiza cachés (`gtk-update-icon-cache`, `update-desktop-database`)

### 2. Paquete Debian/Ubuntu (`.deb`)
```bash
# Desde la raíz del repo
cd packaging/debian
dpkg-buildpackage -us -uc -b
# Genera ../mirror-mirror_0.1.0-1_amd64.deb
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
  -ov -format UDZO "MirrorMirror-0.1.0-macos.dmg"
```

### Firmar y notarizar (requiere Apple Developer Program)
```bash
codesign --deep --force --verify --verbose \
  --sign "Developer ID Application: Tu Nombre" \
  --options runtime \
  "target/release/bundle/macos/MirrorMirror.app"

xcrun notarytool submit "MirrorMirror-0.1.0-macos.dmg" \
  --apple-id "tu@email.com" --team-id "TEAMID" --wait

xcrun stapler staple "target/release/bundle/macos/MirrorMirror.app"
```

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
```powershell
signtool sign /f cert.pfx /p password \
  /tr http://timestamp.digicert.com /td sha256 /fd sha256 \
  target/release/installer/MirrorMirror-0.1.0-windows-setup.exe
```

---

## CI/CD — GitHub Actions (`.github/workflows/release.yml`)

Al pushear una etiqueta `v*`:
1. Compila en **Linux (x86_64)**, **macOS (universal)** y **Windows (x64)**
2. Ejecuta tests
3. Genera artefactos:
   - Linux: binario, `.AppImage`, `.deb`
   - macOS: binario universal, `.app`, `.dmg`
   - Windows: `.exe`, `.msi`
4. Crea **GitHub Release** automática con todos los archivos

### Artefactos por plataforma

| Plataforma | Archivos generados |
|------------|-------------------|
| Linux | `mirror-mirror-linux-x86_64`, `mirror-mirror-linux-x86_64.AppImage`, `mirror-mirror-linux-x86_64.deb` |
| macOS | `mirror-mirror-macos-universal`, `MirrorMirror.app`, `MirrorMirror-macos-universal.dmg` |
| Windows | `mirror-mirror-windows-x64.exe`, `MirrorMirror-0.1.0-windows-setup.exe`, `MirrorMirror-0.1.0.msi` |

---

## Checklist para release

- [ ] Actualizar versión en `Cargo.toml`
- [ ] Actualizar `packaging/arch/PKGBUILD` (pkgver, sha256sums)
- [ ] Actualizar `packaging/debian/changelog`
- [ ] Generar `assets/mirror-mirror.icns` en macOS
- [ ] Tag: `git tag v0.1.0 && git push origin v0.1.0`
- [ ] Verificar GitHub Actions
- [ ] Probar instaladores en VMs limpias
- [ ] (Opcional) Firmar binarios/instaladores
- [ ] Publicar en Flathub, AUR, Homebrew, Chocolatey, Scoop, Winget

---

## Dependencias de sistema en tiempo de ejecución

| Plataforma | Requisitos |
|------------|------------|
| Linux | GTK 3, libdbus, keyring (GNOME Keyring / KWallet / secret-service) |
| macOS | 10.15+ (Catalina) |
| Windows | Windows 10/11 x64 (sin VC++ Redist) |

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
│   ├── macos/                     # build_app.sh
│   └── windows/                   # Installer.iss, build_installer.ps1
├── .github/workflows/release.yml  # CI/CD multiplataforma
├── Cargo.toml                     # metadata.bundle para cargo-bundle
└── LICENSE
```