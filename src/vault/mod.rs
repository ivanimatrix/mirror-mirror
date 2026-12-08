//! Bóveda común de credenciales y perfiles de conexión.
//!
//! Este módulo centraliza dos responsabilidades que antes estaban duplicadas
//! entre `profiles.rs` (sitios y sesiones) y `db/profile.rs` (bases de datos):
//!
//! * [`secret::SecretStore`]: un único envoltorio sobre el llavero del sistema,
//!   con el mismo manejo de errores para todos los protocolos y un respaldo
//!   solo en memoria cuando el daemon de secretos no está disponible.
//! * [`model::ConnectionProfile`]: una vista unificada de cualquier conexión
//!   (`LocalPath`, `Sftp`, `Ftp`, `GitRepo` o `Database`) con metadatos comunes.
//!
//! Los archivos en disco (`sites.json`, `sessions.json` y `db_profiles.json`)
//! siguen guardando únicamente datos no sensibles. Las contraseñas y frases de
//! paso viven exclusivamente en el llavero o, si este falla, en memoria durante
//! la sesión actual; nunca se escriben en texto plano.

pub mod model;
pub mod secret;

pub use model::{
    ConnectionAuth, ConnectionProfile, DatabaseProfile, FtpProfile, ProfileMeta, SshProfile,
};
pub use secret::{
    database_key, keyring_backend, session_key, site_key, CredentialRef, SecretStore, VaultError,
    DB_SECRETS, SSH_SECRETS,
};

use std::path::PathBuf;

/// Entrada seleccionada en el gestor unificado de conexiones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultTarget {
    /// Índice dentro de los sitios SSH/FTP guardados.
    Site(usize),
    /// Identificador estable de un perfil de base de datos.
    Database(String),
}

impl VaultTarget {
    /// Texto estable para comparar selecciones.
    pub fn key(&self) -> String {
        match self {
            VaultTarget::Site(index) => format!("site:{index}"),
            VaultTarget::Database(id) => format!("db:{id}"),
        }
    }
}

/// Carpeta de datos del programa. Conserva el nombre interno «cotejo» (el
/// nombre original del programa) para no perder las sesiones, sitios y perfiles
/// de bases de datos ya guardados.
pub fn config_dir() -> Option<PathBuf> {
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
