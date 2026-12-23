//! Comprobación y aplicación de actualizaciones desde GitHub.
//!
//! La comprobación y la descarga se hacen en segundo plano. La instalación
//! reemplaza el ejecutable en Linux/macOS y usa un script de PowerShell que
//! espera a que la aplicación termine en Windows. Los errores de permisos se
//! muestran al usuario con el enlace de descarga del release.

use eframe::egui::{self, ProgressBar, RichText};
use serde::Deserialize;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const REPO_URL: &str = "https://github.com/ivanimatrix/mirror-mirror";
const LATEST_API: &str = "https://api.github.com/repos/ivanimatrix/mirror-mirror/releases/latest";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Release publicado en GitHub.
#[derive(Debug, Clone)]
pub struct Release {
    /// Versión normalizada, sin la «v» inicial.
    pub version: String,
    pub html_url: String,
    pub notes: String,
    pub published_at: String,
    pub assets: Vec<Asset>,
}

/// Archivo descargable de un release.
#[derive(Debug, Clone)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Resultado de una instalación.
#[allow(dead_code)] // `Restarting` solo se construye en Windows.
pub enum InstallOutcome {
    /// El ejecutable se reemplazó correctamente (Linux/macOS).
    Replaced { restart: PathBuf, message: String },
    /// Windows: el script reemplazará el ejecutable al cerrar la aplicación.
    Restarting { message: String },
    /// No se pudo reemplazar automáticamente; el usuario debe descargarlo.
    Manual { url: String, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetOs {
    Linux,
    Macos,
    Windows,
}

impl TargetOs {
    fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

fn asset_name(target: TargetOs, appimage: bool) -> &'static str {
    match target {
        TargetOs::Windows => "mirror-mirror-windows-x64.exe",
        TargetOs::Macos => "mirror-mirror-macos-universal",
        TargetOs::Linux if appimage => "mirror-mirror-linux-x86_64.AppImage",
        TargetOs::Linux => "mirror-mirror-linux-x86_64",
    }
}

fn asset_suffix(target: TargetOs, appimage: bool) -> &'static str {
    match target {
        TargetOs::Windows => "windows-x64.exe",
        TargetOs::Macos => "macos-universal",
        TargetOs::Linux if appimage => "linux-x86_64.AppImage",
        TargetOs::Linux => "linux-x86_64",
    }
}

/// Elige el archivo adecuado para el sistema en el que se ejecuta la app.
fn select_asset(release: &Release, target: TargetOs, appimage: bool) -> Option<Asset> {
    let expected = asset_name(target, appimage);
    let suffix = asset_suffix(target, appimage);
    release
        .assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(expected))
        // Tolera nombres con la versión delante, por ejemplo
        // `mirror-mirror-0.2.0-linux-x86_64`.
        .or_else(|| {
            release.assets.iter().find(|asset| {
                asset.name.ends_with(suffix)
                    && !(target == TargetOs::Linux
                        && !appimage
                        && (asset.name.ends_with(".AppImage") || asset.name.ends_with(".deb")))
            })
        })
        .cloned()
}

fn parse_release(json: &str) -> Result<Release, String> {
    let raw: GithubRelease =
        serde_json::from_str(json).map_err(|e| format!("respuesta de GitHub no válida: {e}"))?;
    let version = normalize_version(&raw.tag_name);
    if version.is_empty() {
        return Err("GitHub devolvió un release sin versión".into());
    }
    Ok(Release {
        version,
        html_url: raw.html_url,
        notes: raw.body,
        published_at: raw.published_at,
        assets: raw
            .assets
            .into_iter()
            .map(|asset| Asset {
                name: asset.name,
                url: asset.browser_download_url,
                size: asset.size,
            })
            .collect(),
    })
}

fn normalize_version(value: &str) -> String {
    value
        .trim()
        .trim_start_matches(['v', 'V'])
        .trim()
        .to_string()
}

fn version_tuple(value: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_version(value);
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (version_tuple(latest), version_tuple(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

fn agent() -> Result<ureq::Agent, String> {
    let connector =
        native_tls::TlsConnector::new().map_err(|e| format!("No se pudo inicializar TLS: {e}"))?;
    Ok(ureq::AgentBuilder::new()
        .user_agent(concat!("mirror-mirror/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(30))
        .try_proxy_from_env(true)
        .tls_connector(std::sync::Arc::new(connector))
        .build())
}

fn http_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(403, _) => {
            "GitHub limitó las consultas (error 403). Inténtalo de nuevo más tarde.".into()
        }
        ureq::Error::Status(404, _) => {
            "No se encontró información del release en GitHub (error 404).".into()
        }
        ureq::Error::Status(code, response) => {
            format!("GitHub respondió {}: {}", code, response.status_text())
        }
        ureq::Error::Transport(error) => {
            format!("No se pudo conectar con GitHub: {error}")
        }
    }
}

/// Consulta el último release y lo devuelve solo si es más nuevo que la app.
fn check_latest() -> Result<Option<Release>, String> {
    let response = agent()?
        .get(LATEST_API)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(http_error)?;
    let body = response
        .into_string()
        .map_err(|e| format!("No se pudo leer la respuesta de GitHub: {e}"))?;
    let release = parse_release(&body)?;
    Ok(is_newer(&release.version, APP_VERSION).then_some(release))
}

/// Descarga el archivo del release y lo instala.
fn download_and_install(
    release: &Release,
    mut progress: impl FnMut(u64, u64),
) -> Result<InstallOutcome, String> {
    let appimage = std::env::var_os("APPIMAGE");
    let target = TargetOs::current();
    let asset = select_asset(release, target, appimage.is_some()).ok_or_else(|| {
        format!(
            "Este release no incluye un archivo para este sistema. Descárgalo desde {}.",
            release.html_url
        )
    })?;

    let response = agent()?.get(&asset.url).call().map_err(http_error)?;
    let total = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(asset.size);
    let encoded = response
        .header("Content-Encoding")
        .is_some_and(|value| !value.eq_ignore_ascii_case("identity"));
    let mut reader = response.into_reader();
    let mut data = Vec::with_capacity(total.min(200 * 1024 * 1024) as usize);
    let mut buffer = [0u8; 64 * 1024];
    let mut last = Instant::now();
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("Error al descargar la actualización: {e}"))?;
        if read == 0 {
            break;
        }
        data.extend_from_slice(&buffer[..read]);
        if last.elapsed() >= Duration::from_millis(120) {
            progress(data.len() as u64, total);
            last = Instant::now();
        }
    }
    progress(data.len() as u64, total);
    if data.is_empty() {
        return Err("La descarga de la actualización está vacía".into());
    }
    if !encoded && total > 0 && data.len() as u64 != total {
        return Err(format!(
            "La descarga quedó incompleta ({} de {}).",
            format_size(data.len() as u64),
            format_size(total)
        ));
    }
    if !has_executable_magic(target, &data) {
        return Err(
            "El archivo descargado no parece un ejecutable válido para este sistema.".into(),
        );
    }

    install(&data, target, appimage.as_deref(), release)
}

fn has_executable_magic(target: TargetOs, data: &[u8]) -> bool {
    match target {
        TargetOs::Windows => data.starts_with(b"MZ"),
        TargetOs::Linux => data.starts_with(b"\x7fELF"),
        TargetOs::Macos => {
            matches!(
                data.get(..4),
                Some([0xfe, 0xed, 0xfa, 0xcf])
                    | Some([0xcf, 0xfa, 0xed, 0xfe])
                    | Some([0xca, 0xfe, 0xba, 0xbe])
                    | Some([0xbe, 0xba, 0xfe, 0xca])
                    | Some([0xca, 0xfe, 0xba, 0xbf])
                    | Some([0xbf, 0xba, 0xfe, 0xca])
            )
        }
    }
}

fn install(
    data: &[u8],
    target: TargetOs,
    appimage: Option<&OsStr>,
    release: &Release,
) -> Result<InstallOutcome, String> {
    match target {
        TargetOs::Windows => install_windows(data, release),
        TargetOs::Linux | TargetOs::Macos => {
            let path = match appimage {
                Some(path) => PathBuf::from(path),
                None => std::env::current_exe()
                    .map_err(|e| format!("No se pudo localizar la aplicación: {e}"))?,
            };
            match replace_unix(&path, data, release)? {
                InstallOutcome::Replaced { restart, message } => {
                    // En macOS, reiniciar el .app completo conserva el entorno
                    // del bundle; el binario está dentro de Contents/MacOS.
                    #[cfg(target_os = "macos")]
                    let restart = app_bundle(&restart).unwrap_or(restart);
                    Ok(InstallOutcome::Replaced { restart, message })
                }
                other => Ok(other),
            }
        }
    }
}

fn replace_unix(path: &Path, data: &[u8], release: &Release) -> Result<InstallOutcome, String> {
    let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let parent = target.parent().ok_or_else(|| {
        format!(
            "No se pudo determinar la carpeta de instalación de {}",
            target.display()
        )
    })?;
    let temp = parent.join(format!(".mirror-mirror-update-{}", std::process::id()));
    if let Err(error) = fs::write(&temp, data) {
        return Ok(InstallOutcome::Manual {
            url: release.html_url.clone(),
            message: format!(
                "No se pudo escribir la actualización en {}: {error}. Descarga el release e instálalo manualmente.",
                parent.display()
            ),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o755));
    }
    if let Err(error) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        return Ok(InstallOutcome::Manual {
            url: release.html_url.clone(),
            message: format!(
                "No se pudo reemplazar {}: {error}. Descarga el release e instálalo manualmente.",
                target.display()
            ),
        });
    }
    Ok(InstallOutcome::Replaced {
        restart: target,
        message: format!(
            "Actualización {} descargada e instalada. Reinicia la aplicación para usarla.",
            release.version
        ),
    })
}

#[cfg(not(windows))]
fn install_windows(_data: &[u8], release: &Release) -> Result<InstallOutcome, String> {
    Ok(InstallOutcome::Manual {
        url: release.html_url.clone(),
        message: "La actualización automática de Windows no está disponible en este sistema."
            .into(),
    })
}

#[cfg(windows)]
fn install_windows(data: &[u8], release: &Release) -> Result<InstallOutcome, String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("No se pudo localizar la aplicación: {e}"))?;
    let folder = exe
        .parent()
        .ok_or_else(|| format!("No se pudo determinar la carpeta de {}", exe.display()))?;

    // Detección de carpetas protegidas en Windows (Program Files)
    let program_files = std::env::var("ProgramFiles").unwrap_or_default();
    let program_files_x86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();

    let folder_str = folder.to_string_lossy().to_lowercase();
    let in_program_files = folder_str.starts_with(&program_files.to_lowercase())
        || (!program_files_x86.is_empty()
            && folder_str.starts_with(&program_files_x86.to_lowercase()));

    if in_program_files {
        // Migrar a LOCALAPPDATA\Programs\MirrorMirror
        return migrate_and_install(data, release, &exe, &folder);
    }

    // Instalación normal (ya estamos en LOCALAPPDATA u otra carpeta con permisos)
    normal_windows_install(data, release, &exe, &folder)
}

#[cfg(windows)]
fn migrate_and_install(
    data: &[u8],
    release: &Release,
    current_exe: &Path,
    current_folder: &Path,
) -> Result<InstallOutcome, String> {
    use std::os::windows::process::CommandExt;

    // Directorio destino: %LOCALAPPDATA%\Programs\MirrorMirror
    let local_appdata =
        std::env::var("LOCALAPPDATA").map_err(|_| "No se pudo obtener LOCALAPPDATA".to_string())?;
    let target_dir = Path::new(&local_appdata)
        .join("Programs")
        .join("MirrorMirror");
    let target_exe = target_dir.join("mirror-mirror.exe");

    // Crear directorio destino
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("No se pudo crear {}: {}", target_dir.display(), e))?;

    // Escribir el nuevo ejecutable en el destino
    fs::write(&target_exe, data).map_err(|e| {
        format!(
            "No se pudo escribir la actualización en {}: {}",
            target_exe.display(),
            e
        )
    })?;

    // Copiar archivos auxiliares (icono, etc.) si existen
    if let Ok(read_dir) = fs::read_dir(current_folder) {
        for entry in read_dir.flatten() {
            let src = entry.path();
            let dst = target_dir.join(entry.file_name());
            if src.is_file() && src != current_exe && !dst.exists() {
                let _ = fs::copy(&src, &dst);
            }
        }
    }

    // Actualizar/crear accesos directos en Start Menu y Desktop
    if let Err(e) = create_shortcuts(&target_exe) {
        eprintln!("Advertencia: no se pudieron crear accesos directos: {e}");
    }

    // Registrar en "Apps & features" (opcional, para desinstalador limpio)
    if let Err(e) = register_uninstaller(&target_dir, &target_exe, release) {
        eprintln!("Advertencia: no se pudo registrar desinstalador: {e}");
    }

    // Preparar script de migración: cerrar app actual, lanzar nueva desde LOCALAPPDATA
    let script =
        std::env::temp_dir().join(format!("mirror-mirror-migrate-{}.ps1", std::process::id()));
    let script_body = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
Wait-Process -Id {pid}
Start-Sleep -Milliseconds 500
# Lanzar la nueva versión desde LOCALAPPDATA
Start-Process -FilePath {new_exe} -WindowStyle Hidden
# Opcional: intentar limpiar la instalación antigua (requiere admin, ignorar errores)
# Remove-Item -LiteralPath {old_folder} -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force
"#,
        pid = std::process::id(),
        new_exe = ps_literal(&target_exe),
        old_folder = ps_literal(current_folder),
    );
    fs::write(&script, script_body)
        .map_err(|e| format!("No se pudo crear script de migración: {e}"))?;

    let mut command = std::process::Command::new("powershell.exe");
    command
        .arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&script)
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    match command.spawn() {
        Ok(_) => Ok(InstallOutcome::Restarting {
            message: format!(
                "Actualización {} descargada. Se ha migrado la instalación a tu perfil de usuario.\nLa aplicación se cerrará y se reiniciará desde la nueva ubicación.",
                release.version
            ),
        }),
        Err(error) => {
            let _ = fs::remove_file(&script);
            Ok(InstallOutcome::Manual {
                url: release.html_url.clone(),
                message: format!(
                    "No se pudo iniciar la migración: {error}. La nueva versión está en {}.",
                    target_dir.display()
                ),
            })
        }
    }
}

#[cfg(windows)]
fn normal_windows_install(
    data: &[u8],
    release: &Release,
    exe: &Path,
    folder: &Path,
) -> Result<InstallOutcome, String> {
    use std::os::windows::process::CommandExt;

    let new_exe = folder.join(format!(".mirror-mirror-update-{}.exe", std::process::id()));
    if let Err(error) = fs::write(&new_exe, data) {
        return Ok(InstallOutcome::Manual {
            url: release.html_url.clone(),
            message: format!(
                "No se pudo preparar la actualización en {}: {error}. Descarga el release e instálalo manualmente.",
                folder.display()
            ),
        });
    }

    let script =
        std::env::temp_dir().join(format!("mirror-mirror-update-{}.ps1", std::process::id()));
    let script_body = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
Wait-Process -Id {pid}
Start-Sleep -Milliseconds 700
$ok = $false
for ($i = 0; $i -lt 20 -and -not $ok; $i++) {{
    Copy-Item -LiteralPath {new_exe} -Destination {old_exe} -Force
    if ($?) {{ $ok = $true }} else {{ Start-Sleep -Milliseconds 500 }}
}}
Remove-Item -LiteralPath {new_exe} -Force
if (Test-Path -LiteralPath {old_exe}) {{
    Start-Process -FilePath {old_exe}
}}
Remove-Item -LiteralPath $PSCommandPath -Force
"#,
        pid = std::process::id(),
        new_exe = ps_literal(&new_exe),
        old_exe = ps_literal(exe),
    );
    if let Err(error) = fs::write(&script, script_body) {
        let _ = fs::remove_file(&new_exe);
        return Ok(InstallOutcome::Manual {
            url: release.html_url.clone(),
            message: format!(
                "No se pudo preparar el reinicio de la actualización: {error}. Descarga el release e instálalo manualmente."
            ),
        });
    }

    let mut command = std::process::Command::new("powershell.exe");
    command
        .arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&script)
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    match command.spawn() {
        Ok(_) => Ok(InstallOutcome::Restarting {
            message: format!(
                "Actualización {} descargada. La aplicación se cerrará y se reiniciará con la nueva versión.",
                release.version
            ),
        }),
        Err(error) => {
            let _ = fs::remove_file(&new_exe);
            let _ = fs::remove_file(&script);
            Ok(InstallOutcome::Manual {
                url: release.html_url.clone(),
                message: format!(
                    "No se pudo iniciar el actualizador: {error}. Descarga el release e instálalo manualmente."
                ),
            })
        }
    }
}

#[cfg(windows)]
fn create_shortcuts(target_exe: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // Usar PowerShell para crear shortcuts (más simple que COM desde Rust)
    let script = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$ws = New-Object -ComObject WScript.Shell
# Start Menu
$sm = [Environment]::GetFolderPath('StartMenu')
$lnk = $ws.CreateShortcut("$sm\Programs\Mirror Mirror.lnk")
$lnk.TargetPath = '{target}'
$lnk.IconLocation = '{target},0'
$lnk.Save()
# Desktop
$dt = [Environment]::GetFolderPath('Desktop')
$lnk = $ws.CreateShortcut("$dt\Mirror Mirror.lnk")
$lnk.TargetPath = '{target}'
$lnk.IconLocation = '{target},0'
$lnk.Save()
"#,
        target = target_exe.to_string_lossy().replace('\\', "\\\\")
    );

    let ps_script = std::env::temp_dir().join(format!(
        "mirror-mirror-shortcuts-{}.ps1",
        std::process::id()
    ));
    fs::write(&ps_script, script).map_err(|e| e.to_string())?;

    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&ps_script)
        .creation_flags(0x0800_0000);
    let _ = cmd.spawn();
    let _ = fs::remove_file(&ps_script);
    Ok(())
}

#[cfg(windows)]
fn register_uninstaller(
    target_dir: &Path,
    target_exe: &Path,
    release: &Release,
) -> Result<(), String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let uninstall_key = hkcu
        .create_subkey(&format!(
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MirrorMirror_{}",
            std::process::id()
        ))
        .map_err(|e| e.to_string())?
        .0;

    uninstall_key
        .set_value("DisplayName", &"Mirror Mirror")
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value("DisplayVersion", &release.version)
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value("Publisher", &"Ivan Imatrix")
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value("InstallLocation", &target_dir.to_string_lossy().to_string())
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value(
            "UninstallString",
            &format!(r#""{}" --uninstall"#, target_exe.to_string_lossy()),
        )
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value("DisplayIcon", &target_exe.to_string_lossy().to_string())
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value("NoModify", &1u32)
        .map_err(|e| e.to_string())?;
    uninstall_key
        .set_value("NoRepair", &1u32)
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[cfg(windows)]
fn ps_literal(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}

/// Abre una URL en el navegador del sistema.
pub fn open_url(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(target_os = "macos")]
fn app_bundle(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|candidate| {
            candidate
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        })
        .map(Path::to_path_buf)
}

fn restart_app(path: &Path) {
    #[cfg(target_os = "macos")]
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
        return;
    }
    let _ = std::process::Command::new(path).spawn();
}

fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.0} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}

enum UpdateEvent {
    Checked {
        result: Result<Option<Release>, String>,
        manual: bool,
    },
    Progress {
        done: u64,
        total: u64,
    },
    Installed(Result<InstallOutcome, String>),
}

/// Estado de la ventana de actualizaciones de la aplicación.
pub struct UpdateUi {
    tx: Sender<UpdateEvent>,
    rx: Receiver<UpdateEvent>,
    open: bool,
    checking: bool,
    downloading: bool,
    available: Option<Release>,
    progress: (u64, u64),
    message: Option<String>,
    error: Option<String>,
    restart: Option<PathBuf>,
    release_url: String,
    startup_checked: bool,
    close_now: bool,
}
mod icons;
#[cfg(test)]
mod tests;
mod ui;

pub(crate) use icons::refresh_installed_icons;

impl Default for UpdateUi {
    fn default() -> Self {
        Self::new()
    }
}
