//! Comprobación y aplicación de actualizaciones desde GitHub.
//!
//! La comprobación y la descarga se hacen en segundo plano. La instalación
//! reemplaza el ejecutable en Linux/macOS y usa un script de PowerShell que
//! espera a que la aplicación termine en Windows. Los errores de permisos se
//! muestran al usuario con el enlace de descarga del release.

use eframe::egui::{self, vec2, Align2, Color32, ProgressBar, RichText, ScrollArea, Stroke};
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
    use std::os::windows::process::CommandExt;

    let exe =
        std::env::current_exe().map_err(|e| format!("No se pudo localizar la aplicación: {e}"))?;
    let folder = exe
        .parent()
        .ok_or_else(|| format!("No se pudo determinar la carpeta de {}", exe.display()))?;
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
        old_exe = ps_literal(&exe),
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

impl UpdateUi {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            open: false,
            checking: false,
            downloading: false,
            available: None,
            progress: (0, 0),
            message: None,
            error: None,
            restart: None,
            release_url: format!("{REPO_URL}/releases/latest"),
            startup_checked: false,
            close_now: false,
        }
    }

    /// Indica si la ventana de actualizaciones está visible.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Comprueba si hay una versión nueva al abrir el programa, sin molestar
    /// si no hay red o GitHub no responde.
    pub fn startup_check(&mut self, ctx: &egui::Context) {
        if self.startup_checked {
            return;
        }
        self.startup_checked = true;
        if cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Deja que la ventana principal termine de abrirse.
            std::thread::sleep(Duration::from_secs(2));
            let result = check_latest();
            let _ = tx.send(UpdateEvent::Checked {
                result,
                manual: false,
            });
            ctx.request_repaint();
        });
    }

    /// Lanza una comprobación manual (o la inicial).
    pub fn check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.checking || self.downloading {
            return;
        }
        self.checking = true;
        self.error = None;
        if manual {
            self.available = None;
            self.message = Some("Buscando la última versión publicada…".into());
            self.open = true;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = check_latest();
            let _ = tx.send(UpdateEvent::Checked { result, manual });
            ctx.request_repaint();
        });
    }

    /// Procesa los eventos de los hilos de comprobación y descarga.
    pub fn poll(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                UpdateEvent::Checked { result, manual } => {
                    self.checking = false;
                    match result {
                        Ok(Some(release)) => {
                            self.release_url = release.html_url.clone();
                            self.available = Some(release);
                            self.error = None;
                            self.message = None;
                            self.open = true;
                        }
                        Ok(None) => {
                            self.available = None;
                            if manual {
                                self.message = Some(format!(
                                    "No hay una versión más nueva que la actual (v{APP_VERSION})."
                                ));
                                self.open = true;
                            } else {
                                self.message = None;
                            }
                        }
                        Err(error) => {
                            if manual {
                                self.available = None;
                                self.error = Some(error);
                                self.open = true;
                            }
                        }
                    }
                }
                UpdateEvent::Progress { done, total } => {
                    self.downloading = true;
                    self.progress = (done, total);
                }
                UpdateEvent::Installed(result) => {
                    self.downloading = false;
                    match result {
                        Ok(InstallOutcome::Replaced { restart, message }) => {
                            self.available = None;
                            self.error = None;
                            self.message = Some(message);
                            self.restart = Some(restart);
                            self.open = true;
                        }
                        Ok(InstallOutcome::Restarting { message }) => {
                            self.available = None;
                            self.error = None;
                            self.message = Some(message);
                            self.close_now = true;
                            self.open = true;
                        }
                        Ok(InstallOutcome::Manual { url, message }) => {
                            self.available = None;
                            self.error = None;
                            self.message = Some(message);
                            self.release_url = url;
                            self.open = true;
                        }
                        Err(error) => {
                            self.error = Some(error);
                            self.open = true;
                        }
                    }
                }
            }
        }
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        let Some(release) = self.available.clone() else {
            return;
        };
        if self.downloading {
            return;
        }
        self.downloading = true;
        self.error = None;
        self.message = None;
        self.progress = (0, 0);
        self.open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let result = download_and_install(&release, |done, total| {
                let _ = progress_tx.send(UpdateEvent::Progress { done, total });
                progress_ctx.request_repaint();
            });
            let _ = tx.send(UpdateEvent::Installed(result));
            ctx.request_repaint();
        });
    }

    /// Dibuja la ventana de actualizaciones y ejecuta las acciones elegidas.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = true;
        let mut install = false;
        let mut retry = false;
        let mut later = false;
        let mut open_release = false;
        let mut restart = false;

        let release = self.available.clone();
        let checking = self.checking;
        let downloading = self.downloading;
        let progress = self.progress;
        let message = self.message.clone();
        let error = self.error.clone();
        let restart_path = self.restart.clone();

        egui::Window::new("Actualizaciones")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(570.0)
            .show(ctx, |ui| {
                let dark = ui.visuals().dark_mode;
                let accent = if dark {
                    Color32::from_rgb(110, 168, 232)
                } else {
                    Color32::from_rgb(40, 102, 180)
                };

                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(30.0, 30.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 4.0, ui.visuals().selection.bg_fill);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "M",
                        egui::FontId::proportional(16.0),
                        Color32::WHITE,
                    );
                    ui.vertical(|ui| {
                        let title = if release.is_some() {
                            "Actualización disponible"
                        } else if restart_path.is_some() {
                            "Actualización instalada"
                        } else if checking {
                            "Buscando actualizaciones"
                        } else {
                            "Actualizaciones"
                        };
                        ui.label(RichText::new(title).strong().size(16.0));
                        ui.label(
                            RichText::new(format!("Versión actual: v{APP_VERSION}"))
                                .weak()
                                .size(10.5),
                        );
                    });
                });
                ui.add_space(8.0);

                if checking {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Consultando los releases de GitHub…");
                    });
                }

                if downloading {
                    let (done, total) = progress;
                    ui.label(RichText::new("Descargando la actualización…").strong());
                    if total > 0 {
                        let fraction = (done as f32 / total as f32).clamp(0.0, 1.0);
                        ui.add(
                            ProgressBar::new(fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} de {}",
                                format_size(done),
                                format_size(total)
                            ))
                            .weak()
                            .size(10.0),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("{} descargados", format_size(done)));
                        });
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "No cierres la aplicación mientras se descarga. Al terminar se instalará sola.",
                        )
                        .weak()
                        .size(10.5),
                    );
                }

                if let Some(release) = release.as_ref() {
                    ui.label(
                        RichText::new(format!(
                            "Nueva versión disponible: v{}",
                            release.version
                        ))
                        .strong()
                        .size(13.0)
                        .color(accent),
                    );
                    ui.add_space(3.0);
                    if !release.notes.trim().is_empty() {
                        ui.label(RichText::new("Novedades").strong().size(11.0));
                        ui.add_space(2.0);
                        ScrollArea::vertical()
                            .id_salt("update-notes")
                            .max_height(190.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(release.notes.trim()).size(11.0),
                                );
                            });
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Se descargará la versión para este sistema y se instalará automáticamente cuando sea posible. Si el programa está instalado en una carpeta protegida, se te indicará cómo completar la instalación.",
                        )
                        .weak()
                        .size(10.5),
                    );
                }

                if let Some(message) = message.as_ref() {
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(ui.visuals().extreme_bg_color)
                        .stroke(Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color))
                        .rounding(4.0)
                        .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(message).size(11.0));
                        });
                }

                if let Some(error) = error.as_ref() {
                    ui.add_space(6.0);
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        RichText::new(error).size(11.0),
                    );
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    if release.is_some() && !downloading {
                        if ui
                            .add(egui::Button::new(
                                RichText::new("Actualizar ahora").strong(),
                            ))
                            .clicked()
                        {
                            install = true;
                        }
                        if ui.button("Más tarde").clicked() {
                            later = true;
                        }
                    }
                    if restart_path.is_some() {
                        if ui
                            .add(egui::Button::new(
                                RichText::new("Reiniciar ahora").strong(),
                            ))
                            .clicked()
                        {
                            restart = true;
                        }
                        if ui.button("Cerrar").clicked() {
                            later = true;
                        }
                    }
                    if error.is_some()
                        && !downloading
                        && !checking
                        && ui.button("Reintentar").clicked()
                    {
                        retry = true;
                    }
                    if ui.button("Ver en GitHub").clicked() {
                        open_release = true;
                    }
                    if release.is_none()
                        && restart_path.is_none()
                        && error.is_none()
                        && ui.button("Cerrar").clicked()
                    {
                        later = true;
                    }
                });
            });

        if install {
            self.start_install(ctx);
        }
        if retry {
            self.check(ctx, true);
        }
        if open_release {
            open_url(&self.release_url);
        }
        if restart {
            if let Some(path) = restart_path {
                restart_app(&path);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if later {
            self.open = false;
        }
        if !open {
            self.open = false;
        }
        if self.close_now {
            self.close_now = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl Default for UpdateUi {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/ivanimatrix/mirror-mirror/releases/tag/v0.2.0",
        "body": "Novedades de la versión 0.2.0",
        "assets": [
            {"name": "mirror-mirror-linux-x86_64", "browser_download_url": "https://example.test/linux", "size": 100},
            {"name": "mirror-mirror-linux-x86_64.AppImage", "browser_download_url": "https://example.test/appimage", "size": 200},
            {"name": "mirror-mirror-macos-universal", "browser_download_url": "https://example.test/macos", "size": 300},
            {"name": "mirror-mirror-windows-x64.exe", "browser_download_url": "https://example.test/windows", "size": 400}
        ]
    }"#;

    #[test]
    fn detecta_versiones_mas_nuevas() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("0.9.0", "0.9.1"));
    }

    #[test]
    fn interpreta_el_release_de_github() {
        let release = parse_release(SAMPLE).expect("release de prueba");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(release.notes, "Novedades de la versión 0.2.0");
        assert_eq!(release.assets.len(), 4);
    }

    #[test]
    fn elige_el_archivo_segun_el_sistema() {
        let release = parse_release(SAMPLE).expect("release de prueba");
        assert_eq!(
            select_asset(&release, TargetOs::Linux, false)
                .expect("linux")
                .name,
            "mirror-mirror-linux-x86_64"
        );
        assert_eq!(
            select_asset(&release, TargetOs::Linux, true)
                .expect("appimage")
                .name,
            "mirror-mirror-linux-x86_64.AppImage"
        );
        assert_eq!(
            select_asset(&release, TargetOs::Macos, false)
                .expect("macos")
                .name,
            "mirror-mirror-macos-universal"
        );
        assert_eq!(
            select_asset(&release, TargetOs::Windows, false)
                .expect("windows")
                .name,
            "mirror-mirror-windows-x64.exe"
        );
    }

    #[test]
    fn tolera_archivos_con_la_version_delante() {
        let release = parse_release(
            r#"{
                "tag_name": "v1.4.0",
                "html_url": "https://example.test",
                "assets": [
                    {"name": "mirror-mirror-1.4.0-linux-x86_64", "browser_download_url": "https://example.test/linux", "size": 1}
                ]
            }"#,
        )
        .expect("release de prueba");
        assert_eq!(
            select_asset(&release, TargetOs::Linux, false)
                .expect("linux")
                .name,
            "mirror-mirror-1.4.0-linux-x86_64"
        );
    }

    #[test]
    fn la_ventana_de_actualizaciones_se_dibuja() {
        let mut ui = UpdateUi::new();
        ui.open = true;
        ui.available = Some(parse_release(SAMPLE).expect("release de prueba"));
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| ui.show(ctx));
        assert!(ui.open);
    }

    #[cfg(unix)]
    #[test]
    fn reemplaza_el_ejecutable_en_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir =
            std::env::temp_dir().join(format!("mirror-mirror-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("carpeta temporal");
        let app = dir.join("mirror-mirror");
        std::fs::write(&app, b"viejo").expect("binario viejo");
        let release = Release {
            version: "9.9.9".into(),
            html_url: "https://example.test".into(),
            notes: String::new(),
            assets: Vec::new(),
        };

        let outcome = replace_unix(&app, b"nuevo", &release).expect("reemplazo");
        let restart = match outcome {
            InstallOutcome::Replaced { restart, .. } => restart,
            _ => panic!("se esperaba un reemplazo"),
        };
        assert_eq!(std::fs::read(&restart).expect("leer binario"), b"nuevo");
        let mode = std::fs::metadata(&restart)
            .expect("metadatos")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconoce_ejecutables_validos() {
        assert!(has_executable_magic(TargetOs::Linux, b"\x7fELFresto"));
        assert!(has_executable_magic(TargetOs::Windows, b"MZresto"));
        assert!(has_executable_magic(
            TargetOs::Macos,
            &[0xcf, 0xfa, 0xed, 0xfe, 0, 0]
        ));
        assert!(!has_executable_magic(
            TargetOs::Linux,
            b"<html>error</html>"
        ));
        assert!(!has_executable_magic(TargetOs::Windows, b"<html>"));
    }

    #[test]
    fn no_confunde_un_release_sin_version() {
        let result =
            parse_release(r#"{"tag_name": "", "html_url": "https://example.test", "assets": []}"#);
        assert!(result.is_err());
    }
}
