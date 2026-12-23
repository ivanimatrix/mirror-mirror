//! Perfiles de conexión a bases de datos.
//!
//! Un perfil contiene únicamente datos no sensibles: motor, host, puerto,
//! usuario, base de datos y configuración del túnel SSH. Las contraseñas y las
//! frases de paso **nunca** se serializan; se guardan a través de
//! [`crate::vault::SecretStore`] (el llavero del sistema, o un respaldo solo en
//! memoria si el daemon de secretos no está disponible).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::db::{DbEngine, DbError};

/// Archivo de perfiles (sin secretos).
const PROFILES_FILE: &str = "db_profiles.json";
/// Tiempo de conexión por defecto, en segundos.
const DEFAULT_TIMEOUT_SECS: u64 = 10;

/// Método de autenticación del túnel SSH.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshAuth {
    Password,
    Key,
    Agent,
}

/// Configuración del túnel SSH (sin contraseñas ni frases de paso).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTunnelProfile {
    /// Host del servidor SSH.
    pub host: String,
    /// Puerto del servidor SSH (normalmente 22).
    pub port: u16,
    /// Usuario SSH.
    pub user: String,
    /// Método de autenticación.
    pub auth: SshAuth,
    /// Ruta a la clave privada cuando `auth == Key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// Host de la base de datos tal como lo ve el servidor SSH.
    /// Si está vacío se usa el host del perfil.
    #[serde(default)]
    pub db_host: String,
    /// Puerto de la base de datos tal como lo ve el servidor SSH.
    /// Si es 0 se usa el puerto del perfil.
    #[serde(default)]
    pub db_port: u16,
}

impl SshTunnelProfile {
    /// Perfil de túnel con valores por defecto para un servidor SSH.
    pub fn new(host: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port: 22,
            user: user.into(),
            auth: SshAuth::Password,
            key_path: None,
            db_host: String::new(),
            db_port: 0,
        }
    }
}

/// Perfil de conexión a una base de datos.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbProfile {
    /// Identificador estable; se usa como clave en el llavero.
    pub id: String,
    /// Nombre visible en la interfaz.
    pub name: String,
    pub engine: DbEngine,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub database: String,
    /// Ruta al archivo en SQLite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Modo SSL/TLS (`disable`, `prefer`, `require`, `verify-ca`…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_mode: Option<String>,
    /// Parámetros adicionales específicos del motor (por ejemplo `charset`).
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// Túnel SSH opcional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_tunnel: Option<SshTunnelProfile>,
    /// Tiempo máximo para conectar, en segundos.
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: u64,
    /// Contraseña de la base de datos, solo en memoria.
    #[serde(skip)]
    pub password: Option<String>,
    /// Contraseña SSH, solo en memoria.
    #[serde(skip)]
    pub ssh_password: Option<String>,
    /// Frase de paso de la clave SSH, solo en memoria.
    #[serde(skip)]
    pub ssh_passphrase: Option<String>,
    /// Grupo o carpeta lógica para organizar el gestor de conexiones.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// Color o etiqueta libre del perfil.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Última conexión, como «AAAA-MM-DD HH:MM».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
}

impl std::fmt::Debug for DbProfile {
    /// Depuración sin filtrar contraseñas ni frases de paso a los registros.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn redacted(secret: &Option<String>) -> Option<&'static str> {
            secret.as_ref().map(|_| "<oculto>")
        }
        f.debug_struct("DbProfile")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("engine", &self.engine)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("database", &self.database)
            .field("path", &self.path)
            .field("ssl_mode", &self.ssl_mode)
            .field("params", &self.params)
            .field("ssh_tunnel", &self.ssh_tunnel)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("password", &redacted(&self.password))
            .field("ssh_password", &redacted(&self.ssh_password))
            .field("ssh_passphrase", &redacted(&self.ssh_passphrase))
            .field("group", &self.group)
            .field("color", &self.color)
            .field("last_used", &self.last_used)
            .finish()
    }
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

impl DbProfile {
    /// Crea un perfil con el puerto habitual del motor.
    pub fn new(id: impl Into<String>, name: impl Into<String>, engine: DbEngine) -> Self {
        let port = match engine {
            DbEngine::Postgres => 5432,
            DbEngine::MySql => 3306,
            DbEngine::Sqlite => 0,
        };
        Self {
            id: id.into(),
            name: name.into(),
            engine,
            host: if engine == DbEngine::Sqlite {
                String::new()
            } else {
                "localhost".to_string()
            },
            port,
            user: String::new(),
            database: String::new(),
            path: None,
            ssl_mode: None,
            params: BTreeMap::new(),
            ssh_tunnel: None,
            connect_timeout_secs: DEFAULT_TIMEOUT_SECS,
            password: None,
            ssh_password: None,
            ssh_passphrase: None,
            group: String::new(),
            color: None,
            last_used: None,
        }
    }

    /// Tiempo de conexión saneado (entre 1 segundo y 5 minutos).
    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.connect_timeout_secs.clamp(1, 300))
    }

    /// Resumen corto para la lista del administrador (`Motor · destino`).
    pub fn summary_subtitle(&self) -> String {
        match self.engine {
            DbEngine::Sqlite => {
                format!(
                    "SQLite · {}",
                    self.path.as_deref().unwrap_or("archivo desconocido")
                )
            }
            DbEngine::Postgres | DbEngine::MySql => {
                let host = if self.host.is_empty() {
                    "localhost"
                } else {
                    &self.host
                };
                format!("{} · {}", self.engine.name(), host)
            }
        }
    }
}

/// Tipo de secreto guardado en el llavero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    DatabasePassword,
    SshPassword,
    SshPassphrase,
}

impl SecretKind {
    fn suffix(self) -> &'static str {
        match self {
            SecretKind::DatabasePassword => "db-password",
            SecretKind::SshPassword => "ssh-password",
            SecretKind::SshPassphrase => "ssh-passphrase",
        }
    }
}

fn keyring_account(profile_id: &str, kind: SecretKind) -> String {
    crate::vault::database_key(profile_id, kind.suffix())
}

/// Guarda un secreto en el llavero del sistema.
pub fn store_secret(profile_id: &str, kind: SecretKind, secret: &str) -> Result<(), DbError> {
    crate::vault::DB_SECRETS
        .store(&keyring_account(profile_id, kind), secret)
        .map_err(|error| DbError::Keyring(error.to_string()))
}

/// Lee un secreto del llavero. `Ok(None)` si no existe.
pub fn load_secret(profile_id: &str, kind: SecretKind) -> Result<Option<String>, DbError> {
    crate::vault::DB_SECRETS
        .load(&keyring_account(profile_id, kind))
        .map_err(|error| DbError::Keyring(error.to_string()))
}

/// Borra un secreto. No falla si no existía.
pub fn delete_secret(profile_id: &str, kind: SecretKind) -> Result<(), DbError> {
    crate::vault::DB_SECRETS
        .delete(&keyring_account(profile_id, kind))
        .map_err(|error| DbError::Keyring(error.to_string()))
}

/// Borra todos los secretos asociados a un perfil.
pub fn delete_all_secrets(profile_id: &str) -> Result<(), DbError> {
    for kind in [
        SecretKind::DatabasePassword,
        SecretKind::SshPassword,
        SecretKind::SshPassphrase,
    ] {
        delete_secret(profile_id, kind)?;
    }
    Ok(())
}

/// Carpeta de datos del programa (definida en la bóveda común).
fn config_dir() -> Option<PathBuf> {
    crate::vault::config_dir()
}

fn profiles_file() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(PROFILES_FILE))
}

/// Carga los perfiles guardados. Un archivo ausente o inválido produce una
/// lista vacía, igual que en las sesiones de comparación.
pub fn load_profiles() -> Vec<DbProfile> {
    profiles_file()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Guarda los perfiles **sin secretos**.
pub fn save_profiles(profiles: &[DbProfile]) -> Result<(), DbError> {
    let path = profiles_file()
        .ok_or_else(|| DbError::Profile("no se encontró la carpeta de configuración".into()))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| DbError::Profile(e.to_string()))?;
    }
    let json =
        serde_json::to_string_pretty(profiles).map_err(|e| DbError::Profile(e.to_string()))?;
    crate::fsio::write_atomic_private(&path, json.as_bytes())
        .map_err(|e| DbError::Profile(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_with_secrets() -> DbProfile {
        let mut profile = DbProfile::new("perfil-1", "Producción", DbEngine::Postgres);
        profile.host = "db.example.com".into();
        profile.user = "app".into();
        profile.database = "ventas".into();
        profile.ssh_tunnel = Some(SshTunnelProfile {
            host: "bastion.example.com".into(),
            port: 22,
            user: "ivan".into(),
            auth: SshAuth::Key,
            key_path: Some("~/.ssh/id_ed25519".into()),
            db_host: "db.internal".into(),
            db_port: 5432,
        });
        profile.password = Some("secreto-de-base".into());
        profile.ssh_password = Some("secreto-ssh".into());
        profile.ssh_passphrase = Some("frase-de-paso".into());
        profile
    }

    #[test]
    fn los_perfiles_no_serializan_secretos() {
        let profile = profile_with_secrets();
        let json = serde_json::to_string(&profile).expect("serializar perfil");

        assert!(!json.contains("secreto-de-base"));
        assert!(!json.contains("secreto-ssh"));
        assert!(!json.contains("frase-de-paso"));
        assert!(json.contains("bastion.example.com"));

        let restored: DbProfile = serde_json::from_str(&json).expect("deserializar perfil");
        assert!(restored.password.is_none());
        assert!(restored.ssh_password.is_none());
        assert!(restored.ssh_passphrase.is_none());
    }

    #[test]
    fn los_perfiles_sobreviven_ida_y_vuelta() {
        let mut profile = profile_with_secrets();
        profile.password = None;
        profile.ssh_password = None;
        profile.ssh_passphrase = None;

        let json = serde_json::to_string(&profile).expect("serializar perfil");
        let restored: DbProfile = serde_json::from_str(&json).expect("deserializar perfil");
        assert_eq!(restored, profile);
    }

    #[test]
    fn los_perfiles_antiguos_siguen_cargando() {
        let json = r#"{
            "id": "perfil-1",
            "name": "Ventas",
            "engine": "Postgres",
            "host": "db.example.com",
            "port": 5432,
            "user": "app",
            "database": "ventas"
        }"#;
        let profile: DbProfile = serde_json::from_str(json).expect("perfil antiguo");
        assert_eq!(profile.id, "perfil-1");
        assert!(profile.group.is_empty());
        assert!(profile.color.is_none());
        assert!(profile.last_used.is_none());
    }

    #[test]
    fn el_puerto_por_defecto_depende_del_motor() {
        assert_eq!(DbProfile::new("a", "A", DbEngine::Postgres).port, 5432);
        assert_eq!(DbProfile::new("b", "B", DbEngine::MySql).port, 3306);
        assert_eq!(DbProfile::new("c", "C", DbEngine::Sqlite).port, 0);
        assert_eq!(
            DbProfile::new("d", "D", DbEngine::Postgres).timeout(),
            std::time::Duration::from_secs(DEFAULT_TIMEOUT_SECS)
        );
    }
}
