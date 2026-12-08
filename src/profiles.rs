//! Sesiones de comparación guardadas en disco (JSON).
//!
//! Las contraseñas y frases de paso NUNCA se escriben en este archivo: si el
//! usuario lo pide, se guardan en el llavero del sistema (Secret Service en
//! Linux, Llavero de acceso en macOS, Administrador de credenciales en Windows).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Datos de un lado de una sesión (origen y credenciales sin contraseña).
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Profile {
    pub name: String,
    /// "local", "sftp" o "ftp"
    pub kind: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub user: String,
    /// "password", "key" o "agent"
    #[serde(default)]
    pub auth: String,
    #[serde(default)]
    pub key_path: String,
    #[serde(default)]
    pub remote_path: String,
    /// La contraseña (o la frase de la clave) está en el llavero del sistema.
    #[serde(default)]
    pub remember_pw: bool,
    /// Último uso del sitio, como "AAAA-MM-DD HH:MM".
    #[serde(default)]
    pub last_used: Option<String>,
}

/// Carpeta de datos del programa. Conserva el nombre interno «cotejo» (el nombre
/// original del programa) para no perder las sesiones y sitios ya guardados.
pub(crate) fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        // En Windows se usa siempre %APPDATA% (como indica el README), incluso
        // si se abre desde Git Bash con XDG_CONFIG_HOME definido.
        if let Some(a) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(a).join("cotejo"));
        }
        let h = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)?;
        return Some(h.join(".config").join("cotejo"));
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(x).join("cotejo"));
        }
        let h = std::env::var_os("HOME").map(PathBuf::from)?;
        Some(if cfg!(target_os = "macos") {
            h.join("Library").join("Application Support").join("cotejo")
        } else {
            h.join(".config").join("cotejo")
        })
    }
}

// ───────────────────────────── Sesiones de comparación ─────────────────────────────

/// Una comparación guardada: los dos orígenes y las opciones. Sin contraseñas
/// (si se recuerdan, están en el llavero del sistema).
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Session {
    pub name: String,
    /// Origen izquierdo y derecho. Su `name` es la clave del llavero.
    pub left: Profile,
    pub right: Profile,
    /// Rama de git abierta en solo lectura en ese lado, si la había.
    #[serde(default)]
    pub left_branch: Option<String>,
    #[serde(default)]
    pub right_branch: Option<String>,
    #[serde(default)]
    pub only_diff: bool,
    #[serde(default)]
    pub content_only: bool,
    #[serde(default)]
    pub deep: bool,
    #[serde(default = "default_true")]
    pub meta_check: bool,
    /// Oculta en la vista los archivos que ignora el .gitignore de cada lado.
    #[serde(default)]
    pub hide_gitignore_l: bool,
    #[serde(default)]
    pub hide_gitignore_r: bool,
    #[serde(default)]
    pub saved_at: String,
}

fn default_true() -> bool {
    true
}

fn sessions_file() -> Option<PathBuf> {
    config_dir().map(|d| d.join("sessions.json"))
}

pub fn load_sessions() -> Vec<Session> {
    sessions_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_sessions(sessions: &[Session]) -> Result<(), String> {
    let path = sessions_file().ok_or("no se encontró la carpeta de configuración")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(sessions).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())
}

// ───────────────────────────── Sitios remotos ─────────────────────────────

fn sites_file() -> Option<PathBuf> {
    config_dir().map(|d| d.join("sites.json"))
}

/// Sitios remotos guardados (como el gestor de sitios de FileZilla). Sin contraseñas.
pub fn load_sites() -> Vec<Profile> {
    sites_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_sites(sites: &[Profile]) -> Result<(), String> {
    let path = sites_file().ok_or("no se encontró la carpeta de configuración")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(sites).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())
}

// ───────────────────────────── Llavero del sistema ─────────────────────────────

/// Nombre del servicio en el llavero. Se mantiene «cotejo» (nombre original del
/// programa) para seguir leyendo las contraseñas ya guardadas.
const SERVICE: &str = "cotejo";

/// Nombre del almacén de secretos del sistema operativo, para mensajes claros.
pub fn keyring_backend() -> &'static str {
    if cfg!(target_os = "windows") {
        "el Administrador de credenciales de Windows"
    } else if cfg!(target_os = "macos") {
        "el Llavero de macOS"
    } else {
        "el llavero del sistema"
    }
}

fn entry(profile: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, &format!("perfil:{profile}")).map_err(|e| e.to_string())
}

/// Guarda la contraseña de un perfil en el llavero del sistema.
pub fn store_secret(profile: &str, secret: &str) -> Result<(), String> {
    entry(profile)?
        .set_password(secret)
        .map_err(|e| e.to_string())
}

/// Lee la contraseña de un perfil. `Ok(None)` si no hay ninguna guardada.
pub fn load_secret(profile: &str) -> Result<Option<String>, String> {
    match entry(profile)?.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Borra la contraseña de un perfil (no falla si no existía).
pub fn delete_secret(profile: &str) -> Result<(), String> {
    match entry(profile)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}
