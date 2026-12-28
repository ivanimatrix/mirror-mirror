//! Perfil unificado de conexión y sus conversiones.
//!
//! [`ConnectionProfile`] agrupa en un solo tipo los orígenes que el programa
//! sabe abrir (carpeta local, SFTP, FTP, rama de git y base de datos) junto con
//! metadatos comunes: nombre, grupo/carpeta, color/etiqueta y último uso.
//!
//! Los perfiles siguen persistiéndose en sus archivos históricos
//! (`sites.json`, `sessions.json` y `db_profiles.json`) para no romper datos ya
//! guardados; este tipo es la vista común que usan el gestor de conexiones y
//! cualquier código nuevo. **Nunca contiene secretos**: las credenciales se
//! consultan a través de [`crate::vault::SecretStore`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::db::model::DbEngine;
use crate::db::profile::{DbProfile, SshAuth, SshTunnelProfile};
use crate::profiles::Profile;

use super::secret::{database_key, site_key, CredentialRef};

/// Metadatos comunes a cualquier conexión.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileMeta {
    /// Nombre visible.
    pub name: String,
    /// Grupo o carpeta lógica para organizar el gestor.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// Color o etiqueta libre (por ejemplo `prod` o `#c0392b`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Última conexión, como «AAAA-MM-DD HH:MM».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
}

impl ProfileMeta {
    /// Metadatos mínimos con un nombre.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// Método de autenticación de un origen remoto.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionAuth {
    #[default]
    Password,
    Key,
    Agent,
}

impl ConnectionAuth {
    /// Convierte el valor histórico guardado en `Profile::auth`.
    pub fn from_site(value: &str) -> Self {
        match value {
            "key" => Self::Key,
            "agent" => Self::Agent,
            _ => Self::Password,
        }
    }

    /// Valor histórico para `Profile::auth`.
    pub fn as_site_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Key => "key",
            Self::Agent => "agent",
        }
    }

    fn from_ssh(value: SshAuth) -> Self {
        match value {
            SshAuth::Password => Self::Password,
            SshAuth::Key => Self::Key,
            SshAuth::Agent => Self::Agent,
        }
    }

    fn to_ssh(self) -> SshAuth {
        match self {
            Self::Password => SshAuth::Password,
            Self::Key => SshAuth::Key,
            Self::Agent => SshAuth::Agent,
        }
    }
}

fn default_ssh_port() -> u16 {
    22
}

fn default_timeout() -> u64 {
    10
}

/// Datos de un sitio SSH (sin secretos).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshProfile {
    #[serde(flatten)]
    pub meta: ProfileMeta,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub auth: ConnectionAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    #[serde(default)]
    pub remote_path: String,
    /// El secreto debe recordarse en el llavero.
    #[serde(default)]
    pub remember_secret: bool,
}

/// Datos de un sitio FTP (sin secretos).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtpProfile {
    #[serde(flatten)]
    pub meta: ProfileMeta,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub remote_path: String,
    /// FTPS: negociar TLS explícito antes de autenticar.
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub remember_secret: bool,
}

/// Datos de un perfil de base de datos (sin secretos).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseProfile {
    #[serde(flatten)]
    pub meta: ProfileMeta,
    /// Identificador estable; también es la cuenta del llavero.
    pub id: String,
    pub engine: DbEngine,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub database: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_mode: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_tunnel: Option<SshTunnelProfile>,
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: u64,
}

/// Perfil unificado de cualquier conexión del programa.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "snake_case")]
pub enum ConnectionProfile {
    LocalPath {
        #[serde(flatten)]
        meta: ProfileMeta,
        #[serde(default)]
        path: String,
    },
    Sftp(SshProfile),
    Ftp(FtpProfile),
    GitRepo {
        #[serde(flatten)]
        meta: ProfileMeta,
        #[serde(default)]
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    Database(DatabaseProfile),
}

impl ConnectionProfile {
    /// Metadatos comunes.
    pub fn meta(&self) -> &ProfileMeta {
        match self {
            Self::LocalPath { meta, .. } | Self::GitRepo { meta, .. } => meta,
            Self::Sftp(profile) => &profile.meta,
            Self::Ftp(profile) => &profile.meta,
            Self::Database(profile) => &profile.meta,
        }
    }

    /// Metadatos comunes mutables.
    pub fn meta_mut(&mut self) -> &mut ProfileMeta {
        match self {
            Self::LocalPath { meta, .. } | Self::GitRepo { meta, .. } => meta,
            Self::Sftp(profile) => &mut profile.meta,
            Self::Ftp(profile) => &mut profile.meta,
            Self::Database(profile) => &mut profile.meta,
        }
    }

    /// Identificador del protocolo, estable para la interfaz y el JSON.
    pub fn protocol(&self) -> &'static str {
        match self {
            Self::LocalPath { .. } => "local",
            Self::Sftp(_) => "sftp",
            Self::Ftp(_) => "ftp",
            Self::GitRepo { .. } => "git",
            Self::Database(_) => "database",
        }
    }

    /// Nombre legible del protocolo.
    pub fn protocol_label(&self) -> &'static str {
        match self {
            Self::LocalPath { .. } => crate::i18n::tr("Carpeta local"),
            Self::Sftp(_) => crate::i18n::tr("SFTP (SSH)"),
            Self::Ftp(_) => "FTP",
            Self::GitRepo { .. } => crate::i18n::tr("Rama de git"),
            Self::Database(_) => crate::i18n::tr("Base de datos"),
        }
    }

    /// Descripción corta del destino (host, ruta o base de datos).
    pub fn detail(&self) -> String {
        match self {
            Self::LocalPath { path, .. } | Self::GitRepo { path, .. } => path.clone(),
            Self::Sftp(profile) => format!(
                "{}@{}:{}{}",
                profile.user, profile.host, profile.port, profile.remote_path
            ),
            Self::Ftp(profile) => format!(
                "{}@{}:{}{}",
                profile.user, profile.host, profile.port, profile.remote_path
            ),
            Self::Database(profile) => match profile.engine {
                DbEngine::Sqlite => profile.path.clone().unwrap_or_default(),
                DbEngine::Postgres | DbEngine::MySql => format!(
                    "{}@{}:{}/{}",
                    profile.user, profile.host, profile.port, profile.database
                ),
            },
        }
    }

    /// Credenciales que puede recordar este perfil en el llavero.
    pub fn credentials(&self) -> Vec<CredentialRef> {
        match self {
            Self::Sftp(profile) => match profile.auth {
                ConnectionAuth::Password => vec![CredentialRef {
                    label: crate::i18n::tr("Contraseña"),
                    account: site_key(&profile.meta.name),
                    database: false,
                }],
                ConnectionAuth::Key => vec![CredentialRef {
                    label: crate::i18n::tr("Frase de paso de la clave"),
                    account: site_key(&profile.meta.name),
                    database: false,
                }],
                ConnectionAuth::Agent => Vec::new(),
            },
            Self::Ftp(profile) => vec![CredentialRef {
                label: crate::i18n::tr("Contraseña"),
                account: site_key(&profile.meta.name),
                database: false,
            }],
            Self::Database(profile) => {
                let mut credentials = vec![CredentialRef {
                    label: crate::i18n::tr("Contraseña de base de datos"),
                    account: database_key(&profile.id, "db-password"),
                    database: true,
                }];
                if profile.ssh_tunnel.is_some() {
                    credentials.push(CredentialRef {
                        label: crate::i18n::tr("Contraseña SSH"),
                        account: database_key(&profile.id, "ssh-password"),
                        database: true,
                    });
                    credentials.push(CredentialRef {
                        label: crate::i18n::tr("Frase de paso de la clave"),
                        account: database_key(&profile.id, "ssh-passphrase"),
                        database: true,
                    });
                }
                credentials
            }
            Self::LocalPath { .. } | Self::GitRepo { .. } => Vec::new(),
        }
    }

    /// Convierte un sitio guardado en `sites.json`.
    pub fn from_site(profile: &Profile) -> Self {
        let meta = ProfileMeta {
            name: profile.name.clone(),
            group: profile.group.clone(),
            color: profile.color.clone(),
            last_used: profile.last_used.clone(),
        };
        let port = profile.port.trim().parse::<u16>().unwrap_or(22);
        let auth = ConnectionAuth::from_site(&profile.auth);
        let key_path = (!profile.key_path.is_empty()).then(|| profile.key_path.clone());
        match profile.kind.as_str() {
            "sftp" => Self::Sftp(SshProfile {
                meta,
                host: profile.host.clone(),
                port,
                user: profile.user.clone(),
                auth,
                key_path,
                remote_path: profile.remote_path.clone(),
                remember_secret: profile.remember_pw,
            }),
            "ftp" => Self::Ftp(FtpProfile {
                meta,
                host: profile.host.clone(),
                port,
                user: profile.user.clone(),
                remote_path: profile.remote_path.clone(),
                secure: profile.secure,
                remember_secret: profile.remember_pw,
            }),
            _ => Self::LocalPath {
                meta,
                path: profile.path.clone(),
            },
        }
    }

    /// Vuelve al formato guardado en `sites.json` (solo orígenes de carpeta).
    pub fn to_site(&self) -> Option<Profile> {
        let (name, kind, path, host, port, user, auth, key_path, remote_path, secure, remember_pw) =
            match self {
                Self::LocalPath { meta, path } => (
                    meta.name.clone(),
                    "local",
                    path.clone(),
                    String::new(),
                    String::new(),
                    String::new(),
                    "password",
                    String::new(),
                    String::new(),
                    false,
                    false,
                ),
                Self::Sftp(profile) => (
                    profile.meta.name.clone(),
                    "sftp",
                    String::new(),
                    profile.host.clone(),
                    profile.port.to_string(),
                    profile.user.clone(),
                    profile.auth.as_site_str(),
                    profile.key_path.clone().unwrap_or_default(),
                    profile.remote_path.clone(),
                    false,
                    profile.remember_secret,
                ),
                Self::Ftp(profile) => (
                    profile.meta.name.clone(),
                    "ftp",
                    String::new(),
                    profile.host.clone(),
                    profile.port.to_string(),
                    profile.user.clone(),
                    "password",
                    String::new(),
                    profile.remote_path.clone(),
                    profile.secure,
                    profile.remember_secret,
                ),
                Self::GitRepo { .. } | Self::Database(_) => return None,
            };
        Some(Profile {
            name,
            kind: kind.into(),
            path,
            host,
            port,
            user,
            auth: auth.into(),
            key_path,
            remote_path,
            secure,
            remember_pw,
            group: self.meta().group.clone(),
            color: self.meta().color.clone(),
            last_used: self.meta().last_used.clone(),
        })
    }

    /// Convierte un perfil de base de datos guardado en `db_profiles.json`.
    pub fn from_database(profile: &DbProfile) -> Self {
        Self::Database(DatabaseProfile {
            meta: ProfileMeta {
                name: profile.name.clone(),
                group: profile.group.clone(),
                color: profile.color.clone(),
                last_used: profile.last_used.clone(),
            },
            id: profile.id.clone(),
            engine: profile.engine,
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            database: profile.database.clone(),
            path: profile.path.clone(),
            ssl_mode: profile.ssl_mode.clone(),
            params: profile.params.clone(),
            ssh_tunnel: profile.ssh_tunnel.clone(),
            connect_timeout_secs: profile.connect_timeout_secs,
        })
    }

    /// Vuelve al perfil que usa el comparador de bases de datos.
    pub fn to_database(&self) -> Option<DbProfile> {
        let Self::Database(profile) = self else {
            return None;
        };
        Some(DbProfile {
            id: profile.id.clone(),
            name: profile.meta.name.clone(),
            engine: profile.engine,
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            database: profile.database.clone(),
            path: profile.path.clone(),
            ssl_mode: profile.ssl_mode.clone(),
            params: profile.params.clone(),
            ssh_tunnel: profile.ssh_tunnel.clone(),
            connect_timeout_secs: profile.connect_timeout_secs,
            group: profile.meta.group.clone(),
            color: profile.meta.color.clone(),
            last_used: profile.meta.last_used.clone(),
            password: None,
            ssh_password: None,
            ssh_passphrase: None,
        })
    }
}

impl From<&Profile> for ConnectionProfile {
    fn from(profile: &Profile) -> Self {
        Self::from_site(profile)
    }
}

impl From<&DbProfile> for ConnectionProfile {
    fn from(profile: &DbProfile) -> Self {
        Self::from_database(profile)
    }
}

impl From<SshAuth> for ConnectionAuth {
    fn from(auth: SshAuth) -> Self {
        Self::from_ssh(auth)
    }
}

impl From<ConnectionAuth> for SshAuth {
    fn from(auth: ConnectionAuth) -> Self {
        auth.to_ssh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> Profile {
        Profile {
            name: "Web".into(),
            kind: "sftp".into(),
            host: "example.com".into(),
            port: "2222".into(),
            user: "ivan".into(),
            auth: "key".into(),
            key_path: "~/.ssh/id_ed25519".into(),
            remote_path: "/var/www".into(),
            remember_pw: true,
            group: "Producción".into(),
            color: Some("prod".into()),
            last_used: Some("2026-01-01 10:00".into()),
            ..Profile::default()
        }
    }

    fn database() -> DbProfile {
        let mut profile = DbProfile::new("perfil-1", "Ventas", DbEngine::Postgres);
        profile.host = "db.example.com".into();
        profile.user = "app".into();
        profile.database = "ventas".into();
        profile.ssh_tunnel = Some(SshTunnelProfile::new("bastion", "ivan"));
        profile.group = "Producción".into();
        profile.color = Some("db".into());
        profile.last_used = Some("2026-01-02 09:30".into());
        profile
    }

    #[test]
    fn un_sitio_conserva_metadatos_y_protocolo() {
        let original = site();
        let unified = ConnectionProfile::from_site(&original);
        assert_eq!(unified.protocol(), "sftp");
        assert_eq!(unified.protocol_label(), "SFTP (SSH)");
        assert_eq!(unified.meta().group, "Producción");
        assert_eq!(unified.meta().color.as_deref(), Some("prod"));
        assert_eq!(
            unified.meta().last_used.as_deref(),
            Some("2026-01-01 10:00")
        );
        assert!(unified.detail().contains("ivan@example.com:2222"));

        let restored = unified.to_site().expect("volver a sitio");
        assert_eq!(restored.name, original.name);
        assert_eq!(restored.host, original.host);
        assert_eq!(restored.port, original.port);
        assert_eq!(restored.auth, original.auth);
        assert_eq!(restored.remember_pw, original.remember_pw);
        assert_eq!(restored.group, original.group);
        assert_eq!(restored.color, original.color);
    }

    #[test]
    fn una_base_de_datos_conserva_metadatos_y_tunel() {
        let original = database();
        let unified = ConnectionProfile::from_database(&original);
        assert_eq!(unified.protocol(), "database");
        assert_eq!(unified.meta().group, "Producción");
        assert!(unified.detail().contains("app@db.example.com:5432/ventas"));

        let restored = unified.to_database().expect("volver a base de datos");
        assert_eq!(restored.id, original.id);
        assert_eq!(restored.engine, original.engine);
        assert_eq!(restored.ssh_tunnel, original.ssh_tunnel);
        assert_eq!(restored.group, original.group);
        assert_eq!(restored.last_used, original.last_used);
    }

    #[test]
    fn los_perfiles_unificados_no_contienen_secretos() {
        let unified = ConnectionProfile::from_database(&database());
        let json = serde_json::to_string(&unified).expect("serializar perfil unificado");
        assert!(!json.contains("\"password\":"));
        assert!(!json.contains("\"ssh_password\":"));
        assert!(!json.contains("\"ssh_passphrase\":"));
        assert!(json.contains("db.example.com"));
    }

    #[test]
    fn los_perfiles_unificados_sobreviven_el_json() {
        let sftp = ConnectionProfile::from_site(&site());
        let json = serde_json::to_string(&sftp).expect("serializar sitio");
        let restored: ConnectionProfile = serde_json::from_str(&json).expect("deserializar sitio");
        assert_eq!(restored, sftp);
        assert_eq!(restored.protocol(), "sftp");
        assert_eq!(restored.meta().group, "Producción");

        let database = ConnectionProfile::from_database(&database());
        let json = serde_json::to_string(&database).expect("serializar base de datos");
        let restored: ConnectionProfile =
            serde_json::from_str(&json).expect("deserializar base de datos");
        assert_eq!(restored, database);
        assert_eq!(restored.protocol(), "database");
    }

    #[test]
    fn las_credenciales_dependen_del_protocolo() {
        let sftp = ConnectionProfile::from_site(&site());
        let credentials = sftp.credentials();
        assert_eq!(credentials.len(), 1);
        assert_eq!(credentials[0].label, "Frase de paso de la clave");
        assert!(!credentials[0].database);

        let db = ConnectionProfile::from_database(&database());
        let credentials = db.credentials();
        assert_eq!(credentials.len(), 3);
        assert!(credentials.iter().all(|c| c.database));

        let local = ConnectionProfile::LocalPath {
            meta: ProfileMeta::named("Local"),
            path: "/tmp".into(),
        };
        assert!(local.credentials().is_empty());
    }
}
