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
    /// FTPS: TLS explícito para este sitio FTP.
    #[serde(default)]
    pub secure: bool,
    /// La contraseña (o la frase de la clave) está en el llavero del sistema.
    #[serde(default)]
    pub remember_pw: bool,
    /// Último uso del sitio, como "AAAA-MM-DD HH:MM".
    #[serde(default)]
    pub last_used: Option<String>,
    /// Grupo o carpeta lógica para organizar el gestor de conexiones.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// Color o etiqueta libre del perfil.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Carpeta de datos del programa (definida en la bóveda común).
pub(crate) fn config_dir() -> Option<PathBuf> {
    crate::vault::config_dir()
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
    /// Rama de git abierta en ese lado, si la había.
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
    /// Textos literales (uno por línea) cuya única diferencia se oculta al comparar carpetas, por panel.
    #[serde(default)]
    pub text_exclusions_l: String,
    #[serde(default)]
    pub text_exclusions_r: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Exclusiones basadas en diferencias detectadas, con patrón y tipo (literal/regex), por panel.
    pub diff_exclusions_l: Vec<crate::workspace::DiffExclusion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff_exclusions_r: Vec<crate::workspace::DiffExclusion>,
    /// Rutas relativas excluidas manualmente (archivos o carpetas) que se
    /// ocultan de ambos paneles sin borrarlas del disco.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_paths: Vec<PathBuf>,
    /// Oculta en la vista los archivos que ignora el .gitignore de cada lado.
    #[serde(default)]
    pub hide_gitignore_l: bool,
    #[serde(default)]
    pub hide_gitignore_r: bool,
    /// Última modificación de la sesión, como "AAAA-MM-DD HH:MM".
    #[serde(default)]
    pub saved_at: String,
    /// Fecha de creación de la sesión, como "AAAA-MM-DD HH:MM".
    #[serde(default)]
    pub created_at: String,
}

impl Session {
    /// Fecha de creación visible; las sesiones antiguas usan su última modificación.
    pub fn created_at_label(&self) -> String {
        if self.created_at.trim().is_empty() {
            self.saved_at.clone()
        } else {
            self.created_at.clone()
        }
    }

    /// Fecha de creación que debe conservar una sesión al volver a guardarse.
    pub fn preserving_created_at(existing: Option<&Self>, now: &str) -> String {
        existing
            .map(Self::created_at_label)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| now.to_string())
    }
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
    let path = sessions_file().ok_or(crate::i18n::tr("no se encontró la carpeta de configuración"))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(sessions).map_err(|e| e.to_string())?;
    crate::fsio::write_atomic_private(&path, json.as_bytes())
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
    let path = sites_file().ok_or(crate::i18n::tr("no se encontró la carpeta de configuración"))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(sites).map_err(|e| e.to_string())?;
    crate::fsio::write_atomic_private(&path, json.as_bytes())
}

// ───────────────────────────── Llavero del sistema ─────────────────────────────

/// Nombre del almacén de secretos del sistema operativo, para mensajes claros.
pub fn keyring_backend() -> &'static str {
    crate::vault::keyring_backend()
}

/// Guarda la contraseña de un perfil en el llavero del sistema.
pub fn store_secret(profile: &str, secret: &str) -> Result<(), String> {
    crate::vault::SSH_SECRETS
        .store(profile, secret)
        .map_err(|e| e.to_string())
}

/// Lee la contraseña de un perfil. `Ok(None)` si no hay ninguna guardada.
pub fn load_secret(profile: &str) -> Result<Option<String>, String> {
    crate::vault::SSH_SECRETS
        .load(profile)
        .map_err(|e| e.to_string())
}

/// Borra la contraseña de un perfil (no falla si no existía).
pub fn delete_secret(profile: &str) -> Result<(), String> {
    crate::vault::SSH_SECRETS
        .delete(profile)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_perfiles_antiguos_siguen_cargando() {
        let json = r#"{
            "name": "web",
            "kind": "sftp",
            "host": "example.com",
            "port": "22",
            "user": "ivan",
            "auth": "password",
            "remember_pw": true
        }"#;
        let profile: Profile = serde_json::from_str(json).expect("perfil antiguo");
        assert_eq!(profile.name, "web");
        assert!(profile.group.is_empty());
        assert!(profile.color.is_none());
    }

    #[test]
    fn las_sesiones_antiguas_sin_created_at_siguen_cargando() {
        let json = r#"{
            "name": "proyecto",
            "left": { "name": "izq", "kind": "local", "path": "/tmp/a" },
            "right": { "name": "der", "kind": "local", "path": "/tmp/b" },
            "saved_at": "2026-01-01 10:00"
        }"#;
        let session: Session = serde_json::from_str(json).expect("sesión antigua");
        assert_eq!(session.name, "proyecto");
        assert_eq!(session.saved_at, "2026-01-01 10:00");
        assert!(session.created_at.is_empty());
    }

    #[test]
    fn la_sesion_guarda_exclusiones_manuales_y_diferencias() {
        use crate::workspace::{DiffExclusion, ExclusionKind};
        let session = Session {
            name: "proyecto".into(),
            left: Profile {
                name: "izq".into(),
                kind: "local".into(),
                path: "/tmp/a".into(),
                ..Profile::default()
            },
            right: Profile {
                name: "der".into(),
                kind: "local".into(),
                path: "/tmp/b".into(),
                ..Profile::default()
            },
            diff_exclusions_l: vec![DiffExclusion {
                pattern: "^version:".into(),
                kind: ExclusionKind::Regex,
            }],
            diff_exclusions_r: vec![DiffExclusion {
                pattern: "aviso".into(),
                kind: ExclusionKind::Literal,
            }],
            excluded_paths: vec![
                PathBuf::from("docs"),
                PathBuf::from("build/out.log"),
            ],
            ..Session::default()
        };
        let json = serde_json::to_string(&session).expect("serializar sesión");
        let restored: Session = serde_json::from_str(&json).expect("cargar sesión");
        assert_eq!(restored.excluded_paths, session.excluded_paths);
        assert_eq!(restored.diff_exclusions_l, session.diff_exclusions_l);
        assert_eq!(restored.diff_exclusions_r, session.diff_exclusions_r);
    }

    #[test]
    fn los_sitios_y_sesiones_no_guardan_secretos() {
        let profile = Profile {
            name: "web".into(),
            kind: "sftp".into(),
            host: "example.com".into(),
            remember_pw: true,
            ..Profile::default()
        };
        let json = serde_json::to_string(&profile).expect("serializar perfil");
        assert!(!json.contains("\"password\":"));
        assert!(!json.contains("\"passphrase\":"));
    }
}
