//! Actualización de los iconos instalados por el sistema.
//!
//! El actualizador reemplaza el ejecutable, pero los iconos viven fuera de él:
//! `share/icons` y el archivo `.desktop` en Linux, `Contents/Resources` en el
//! `.app` de macOS y `icon.ico` junto al ejecutable en Windows. Este módulo
//! incrusta los iconos de la versión actual y los reinstala al arrancar, de
//! forma que una actualización desde cualquier versión anterior también
//! actualice el icono.

use std::fs;
use std::path::Path;
#[cfg(not(target_os = "windows"))]
use std::path::PathBuf;
use std::process::Command;
#[cfg(target_os = "macos")]
use std::time::SystemTime;

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const PNG_SIZES: [(&str, &[u8]); 7] = [
    ("16", include_bytes!("../../assets/icon-16.png")),
    ("32", include_bytes!("../../assets/icon-32.png")),
    ("48", include_bytes!("../../assets/icon-48.png")),
    ("64", include_bytes!("../../assets/icon-64.png")),
    ("128", include_bytes!("../../assets/icon-128.png")),
    ("256", include_bytes!("../../assets/icon-256.png")),
    ("512", include_bytes!("../../assets/icon-512.png")),
];
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const SVG_ICON: &[u8] = include_bytes!("../../assets/icon.svg");
#[cfg(target_os = "windows")]
const WINDOWS_ICON: &[u8] = include_bytes!("../../assets/icon.ico");

#[cfg(target_os = "macos")]
const ICONSET: [(&str, &[u8]); 10] = [
    (
        "icon_16x16.png",
        include_bytes!("../../assets/icon.iconset/icon_16x16.png"),
    ),
    (
        "icon_16x16@2x.png",
        include_bytes!("../../assets/icon.iconset/icon_16x16@2x.png"),
    ),
    (
        "icon_32x32.png",
        include_bytes!("../../assets/icon.iconset/icon_32x32.png"),
    ),
    (
        "icon_32x32@2x.png",
        include_bytes!("../../assets/icon.iconset/icon_32x32@2x.png"),
    ),
    (
        "icon_128x128.png",
        include_bytes!("../../assets/icon.iconset/icon_128x128.png"),
    ),
    (
        "icon_128x128@2x.png",
        include_bytes!("../../assets/icon.iconset/icon_128x128@2x.png"),
    ),
    (
        "icon_256x256.png",
        include_bytes!("../../assets/icon.iconset/icon_256x256.png"),
    ),
    (
        "icon_256x256@2x.png",
        include_bytes!("../../assets/icon.iconset/icon_256x256@2x.png"),
    ),
    (
        "icon_512x512.png",
        include_bytes!("../../assets/icon.iconset/icon_512x512.png"),
    ),
    (
        "icon_512x512@2x.png",
        include_bytes!("../../assets/icon.iconset/icon_512x512@2x.png"),
    ),
];

/// Reinstala los iconos de la versión actual en la instalación detectada.
/// Es una operación de mejor esfuerzo: un permiso denegado no debe impedir el
/// arranque ni la actualización del ejecutable.
pub(crate) fn refresh_installed_icons() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = exe.canonicalize().unwrap_or(exe);
    #[cfg(target_os = "windows")]
    refresh_windows(&exe);
    #[cfg(target_os = "macos")]
    refresh_macos(&exe);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    refresh_linux(&exe);
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn refresh_linux(exe: &Path) {
    let Some(data_root) = linux_data_root(exe) else {
        return;
    };
    if !has_installed_icon(&data_root) {
        return;
    }
    if install_linux_icons(&data_root) {
        refresh_linux_caches(&data_root);
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn linux_data_root(exe: &Path) -> Option<PathBuf> {
    if std::env::var_os("APPIMAGE").is_some() {
        return xdg_data_home();
    }
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        // Ejecutable portable fuera de un prefijo instalado: los iconos de
        // escritorio no existen y no se inventan.
        return None;
    }
    Some(bin.parent()?.join("share"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn xdg_data_home() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("XDG_DATA_HOME") {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return Some(path);
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn has_installed_icon(data_root: &Path) -> bool {
    let hicolor = data_root.join("icons/hicolor");
    PNG_SIZES.iter().any(|(size, _)| {
        hicolor
            .join(format!("{size}x{size}/apps/mirror-mirror.png"))
            .exists()
    }) || data_root
        .join("applications/mirror-mirror.desktop")
        .exists()
}

/// Instala los PNG, SVG y fija `Icon=mirror-mirror` en el `.desktop` existente.
/// Devuelve `true` si cambió algún archivo.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(super) fn install_linux_icons(data_root: &Path) -> bool {
    if !has_installed_icon(data_root) {
        return false;
    }
    let mut changed = false;
    for (size, bytes) in PNG_SIZES {
        let path = data_root.join(format!(
            "icons/hicolor/{size}x{size}/apps/mirror-mirror.png"
        ));
        changed |= write_if_changed(&path, bytes);
    }
    changed |= write_if_changed(
        &data_root.join("icons/hicolor/scalable/apps/mirror-mirror.svg"),
        SVG_ICON,
    );

    // Actualiza el icono de los escritorios conocidos sin tocar su `Exec`.
    let applications = data_root.join("applications");
    if let Ok(entries) = fs::read_dir(&applications) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let is_mirror_desktop = text.lines().any(|line| {
                let line = line.trim();
                line == "Name=Mirror Mirror"
                    || (line.starts_with("Icon=") && line.contains("mirror-mirror"))
            });
            if !is_mirror_desktop {
                continue;
            }
            let updated = text
                .lines()
                .map(|line| {
                    if line.trim_start().starts_with("Icon=") {
                        "Icon=mirror-mirror"
                    } else {
                        line
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            if updated != text {
                changed |= write_if_changed(&path, updated.as_bytes());
            }
        }
    }
    changed
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn refresh_linux_caches(data_root: &Path) {
    let icons = data_root.join("icons/hicolor");
    if icons.is_dir() {
        let _ = Command::new("gtk-update-icon-cache")
            .arg("-f")
            .arg("-t")
            .arg(&icons)
            .output();
    }
    let applications = data_root.join("applications");
    if applications.is_dir() {
        let _ = Command::new("update-desktop-database")
            .arg(&applications)
            .output();
    }
}

#[cfg(target_os = "windows")]
fn refresh_windows(exe: &Path) {
    let Some(folder) = exe.parent() else {
        return;
    };
    let icon = folder.join("icon.ico");
    if icon.exists() && write_if_changed(&icon, WINDOWS_ICON) {
        // Best effort: Explorer mantiene una caché de iconos. Este comando la
        // refresca en Windows 10/11 sin requerir reiniciar el explorador.
        use std::os::windows::process::CommandExt;
        let _ = Command::new("ie4uinit.exe")
            .arg("-show")
            .creation_flags(0x0800_0000)
            .spawn();
    }
}

#[cfg(target_os = "macos")]
fn refresh_macos(exe: &Path) {
    let Some(resources) = macos_resources(exe) else {
        return;
    };
    let target = resources.join("mirror-mirror.icns");
    if !target.exists() {
        return;
    }
    let Some(icon) = generate_icns() else {
        return;
    };
    if !write_if_changed(&target, &icon) {
        return;
    }
    // Cambiar la fecha del bundle ayuda a Finder a recargar el icono.
    if let Some(bundle) = resources.parent().and_then(Path::parent) {
        if let Ok(handle) = fs::File::open(bundle) {
            let _ = handle.set_modified(SystemTime::now());
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_resources(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    Some(contents.join("Resources"))
}

#[cfg(target_os = "macos")]
fn generate_icns() -> Option<Vec<u8>> {
    let root = std::env::temp_dir().join(format!("mirror-mirror-icons-{}", std::process::id()));
    let iconset = root.join("icon.iconset");
    fs::create_dir_all(&iconset).ok()?;
    for (name, bytes) in ICONSET {
        fs::write(iconset.join(name), bytes).ok()?;
    }
    let output = root.join("mirror-mirror.icns");
    let status = Command::new("/usr/bin/iconutil")
        .arg("-c")
        .arg("icns")
        .arg(&iconset)
        .arg("-o")
        .arg(&output)
        .status()
        .ok()?;
    let result = if status.success() {
        fs::read(&output).ok()
    } else {
        None
    };
    let _ = fs::remove_dir_all(&root);
    result
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> bool {
    if fs::read(path).is_ok_and(|existing| existing == bytes) {
        return false;
    }
    if let Some(parent) = path.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    if fs::write(path, bytes).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o644));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn reinstala_png_svg_y_conserva_el_exec_del_desktop() {
        let dir = tempfile::tempdir().expect("temporal");
        let desktop = dir.path().join("applications/mirror-mirror.desktop");
        std::fs::create_dir_all(desktop.parent().expect("padre")).expect("dir");
        std::fs::write(
            &desktop,
            "[Desktop Entry]\nExec=/ruta/mirror-mirror\nIcon=/ruta/mirror-mirror.png\n",
        )
        .expect("desktop");
        let old_icon = dir
            .path()
            .join("icons/hicolor/256x256/apps/mirror-mirror.png");
        std::fs::create_dir_all(old_icon.parent().expect("padre")).expect("dir");
        std::fs::write(&old_icon, b"viejo").expect("icono viejo");

        assert!(install_linux_icons(dir.path()));
        let png = std::fs::read(&old_icon).expect("icono nuevo");
        assert_eq!(png, PNG_SIZES[5].1);
        let svg = std::fs::read(
            dir.path()
                .join("icons/hicolor/scalable/apps/mirror-mirror.svg"),
        )
        .expect("svg");
        assert_eq!(svg, SVG_ICON);
        let text = std::fs::read_to_string(&desktop).expect("desktop leído");
        assert!(text.contains("Exec=/ruta/mirror-mirror"));
        assert!(text.contains("Icon=mirror-mirror"));
        assert!(!text.contains("/ruta/mirror-mirror.png"));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn detecta_el_prefijo_solo_si_el_ejecutable_esta_en_bin() {
        assert_eq!(
            linux_data_root(Path::new("/home/u/.local/bin/mirror-mirror")),
            Some(PathBuf::from("/home/u/.local/share"))
        );
        assert_eq!(linux_data_root(Path::new("/opt/mirror-mirror")), None);
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn no_toca_un_prefijo_sin_iconos_instalados() {
        let dir = tempfile::tempdir().expect("temporal");
        assert!(!has_installed_icon(dir.path()));
        assert!(!install_linux_icons(dir.path()));
    }

    #[test]
    fn escribe_solo_si_cambia() {
        let dir = tempfile::tempdir().expect("temporal");
        let path = dir.path().join("icon.bin");
        assert!(write_if_changed(&path, b"uno"));
        assert!(!write_if_changed(&path, b"uno"));
        assert!(write_if_changed(&path, b"dos"));
        assert_eq!(std::fs::read(path).expect("leer"), b"dos");
    }
}
