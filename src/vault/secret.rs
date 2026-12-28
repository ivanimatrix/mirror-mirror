//! Almacén único de secretos sobre el llavero del sistema.
//!
//! Todas las contraseñas y frases de paso del programa pasan por
//! [`SecretStore`]. Si el llavero no está disponible (por ejemplo, un servidor
//! sin sesión gráfica o un daemon de Secret Service detenido), el secreto se
//! conserva **solo en memoria** para que la sesión actual siga funcionando y se
//! devuelve un error accionable para que la interfaz avise de que no se
//! recordará al cerrar.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Servicio de sitios y sesiones en el llavero.
const SSH_SERVICE: &str = "mirror-mirror";
/// Servicio de perfiles de bases de datos en el llavero.
const DB_SERVICE: &str = "mirror-mirror-db";

/// Error homogéneo del almacén de secretos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// El llavero del sistema no está disponible; el secreto se conservó en
    /// memoria para esta sesión.
    Unavailable(String),
    /// El llavero respondió con otro error (credencial inválida, codificación…).
    Backend(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::Unavailable(reason) => {
                write!(f, "{}", crate::trf!("el llavero del sistema no está disponible ({reason})", reason = reason))
            }
            VaultError::Backend(reason) => write!(f, "{}", crate::trf!("error del llavero del sistema ({reason})", reason = reason)),
        }
    }
}

impl std::error::Error for VaultError {}

/// Nombre del almacén de secretos del sistema operativo, para mensajes claros.
pub fn keyring_backend() -> &'static str {
    if cfg!(target_os = "windows") {
        crate::i18n::tr("el Administrador de credenciales de Windows")
    } else if cfg!(target_os = "macos") {
        crate::i18n::tr("el Llavero de macOS")
    } else {
        crate::i18n::tr("el llavero del sistema")
    }
}

/// Envoltorio único sobre `keyring` para un servicio concreto.
///
/// Los servicios `mirror-mirror` y `mirror-mirror-db` se mantienen separados
/// para que las credenciales de sesiones/sitios y las de bases de datos no se
/// mezclen entre sí.
pub struct SecretStore {
    service: &'static str,
    memory: Mutex<BTreeMap<String, String>>,
    /// El llavero falló al menos una vez en esta sesión.
    degraded: AtomicBool,
    /// Modo de prueba: no toca el llavero.
    memory_only: bool,
}

impl SecretStore {
    /// Crea un almacén respaldado por el llavero del sistema.
    pub const fn new(service: &'static str) -> Self {
        Self {
            service,
            memory: Mutex::new(BTreeMap::new()),
            degraded: AtomicBool::new(false),
            memory_only: false,
        }
    }

    /// Almacén aislado que solo usa memoria (pruebas).
    #[cfg(test)]
    pub(crate) fn in_memory(service: &'static str) -> Self {
        Self {
            service,
            memory: Mutex::new(BTreeMap::new()),
            degraded: AtomicBool::new(false),
            memory_only: true,
        }
    }

    /// Nombre legible del respaldo usado.
    pub fn backend_name(&self) -> &'static str {
        keyring_backend()
    }

    /// Indica si el llavero falló en esta sesión y se está usando el respaldo.
    pub fn is_degraded(&self) -> bool {
        self.degraded.load(Ordering::Relaxed)
    }

    fn memory(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        // Un pánico previo no debe impedir seguir usando el respaldo en memoria.
        self.memory
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn entry(&self, account: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(self.service, account).map_err(classify)
    }

    fn system_store(&self, account: &str, secret: &str) -> Result<(), VaultError> {
        self.entry(account)?.set_password(secret).map_err(classify)
    }

    fn system_load(&self, account: &str) -> Result<Option<String>, VaultError> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(classify(error)),
        }
    }

    fn system_delete(&self, account: &str) -> Result<(), VaultError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(classify(error)),
        }
    }

    /// Guarda un secreto. Si el llavero falla, lo conserva en memoria y
    /// devuelve [`VaultError::Unavailable`] para que la interfaz avise.
    pub fn store(&self, account: &str, secret: &str) -> Result<(), VaultError> {
        if self.memory_only {
            self.memory()
                .insert(account.to_string(), secret.to_string());
            return Ok(());
        }
        match self.system_store(account, secret) {
            Ok(()) => {
                self.memory().remove(account);
                Ok(())
            }
            Err(error) => {
                // Respaldo seguro: el secreto sigue disponible en esta sesión,
                // pero nunca se escribe en disco.
                self.degraded.store(true, Ordering::Relaxed);
                self.memory()
                    .insert(account.to_string(), secret.to_string());
                Err(error)
            }
        }
    }

    /// Lee un secreto. `Ok(None)` si no hay ninguno guardado.
    pub fn load(&self, account: &str) -> Result<Option<String>, VaultError> {
        if let Some(secret) = self.memory().get(account).cloned() {
            return Ok(Some(secret));
        }
        if self.memory_only {
            return Ok(None);
        }
        match self.system_load(account) {
            Ok(secret) => Ok(secret),
            Err(error) => {
                self.degraded.store(true, Ordering::Relaxed);
                Err(error)
            }
        }
    }

    /// Indica si hay un secreto guardado (en el llavero o en el respaldo).
    pub fn has(&self, account: &str) -> bool {
        if self.memory().contains_key(account) {
            return true;
        }
        if self.memory_only {
            return false;
        }
        self.system_load(account).ok().flatten().is_some()
    }

    /// Borra un secreto. No falla si no existía.
    pub fn delete(&self, account: &str) -> Result<(), VaultError> {
        self.memory().remove(account);
        if self.memory_only {
            return Ok(());
        }
        match self.system_delete(account) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.degraded.store(true, Ordering::Relaxed);
                Err(error)
            }
        }
    }
}

fn classify(error: keyring::Error) -> VaultError {
    match error {
        keyring::Error::NoEntry => VaultError::Backend(crate::i18n::tr("no hay ninguna credencial guardada").into()),
        keyring::Error::PlatformFailure(reason) => VaultError::Unavailable(reason.to_string()),
        keyring::Error::NoStorageAccess(reason) => VaultError::Unavailable(reason.to_string()),
        other => VaultError::Backend(other.to_string()),
    }
}

/// Llavero de sitios SSH/FTP y sesiones de comparación.
pub static SSH_SECRETS: SecretStore = SecretStore::new(SSH_SERVICE);
/// Llavero de perfiles de bases de datos (contraseña, SSH y frase de paso).
pub static DB_SECRETS: SecretStore = SecretStore::new(DB_SERVICE);

/// Clave del llavero para un sitio SSH/FTP guardado.
pub fn site_key(name: &str) -> String {
    format!("sitio:{name}")
}

/// Clave del llavero para un lado de una sesión de comparación.
pub fn session_key(session: &str, tag: &str) -> String {
    format!("sesion:{session}:{tag}")
}

/// Clave del llavero para un secreto de un perfil de base de datos.
pub fn database_key(profile_id: &str, suffix: &str) -> String {
    format!("db:{profile_id}:{suffix}")
}

/// Referencia a una credencial concreta de un perfil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRef {
    /// Texto visible («Contraseña», «Contraseña SSH», «Frase de la clave»…).
    pub label: &'static str,
    /// Cuenta usada en el llavero.
    pub account: String,
    /// `true` si vive en el llavero de bases de datos.
    pub database: bool,
}

impl CredentialRef {
    /// Llavero donde se guarda esta credencial.
    pub fn store(&self) -> &'static SecretStore {
        if self.database {
            &DB_SECRETS
        } else {
            &SSH_SECRETS
        }
    }

    /// Indica si el secreto está presente en el llavero (o en el respaldo).
    pub fn exists(&self) -> bool {
        self.store().has(&self.account)
    }

    /// Borra la credencial. No falla si ya no existía.
    pub fn forget(&self) -> Result<(), VaultError> {
        self.store().delete(&self.account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_respaldo_en_memoria_guarda_lee_y_borra() {
        let store = SecretStore::in_memory("pruebas");
        assert!(!store.has("perfil:uno"));
        assert_eq!(store.load("perfil:uno").expect("leer vacío"), None);

        store
            .store("perfil:uno", "secreto")
            .expect("guardar en memoria");
        assert!(store.has("perfil:uno"));
        assert_eq!(
            store.load("perfil:uno").expect("leer respaldo"),
            Some("secreto".into())
        );

        store.delete("perfil:uno").expect("borrar");
        assert!(!store.has("perfil:uno"));
        assert_eq!(store.load("perfil:uno").expect("leer tras borrar"), None);
        // Borrar dos veces no falla.
        store.delete("perfil:uno").expect("borrar de nuevo");
    }

    #[test]
    fn las_claves_conservan_el_formato_historico() {
        assert_eq!(site_key("producción"), "sitio:producción");
        assert_eq!(session_key("mi sesión", "izq"), "sesion:mi sesión:izq");
        assert_eq!(
            database_key("perfil-1", "db-password"),
            "db:perfil-1:db-password"
        );
    }

    #[test]
    fn las_referencias_apuntan_al_llavero_correcto() {
        let site = CredentialRef {
            label: "Contraseña",
            account: "sitio:web".into(),
            database: false,
        };
        let db = CredentialRef {
            label: "Contraseña SSH",
            account: "db:perfil-1:ssh-password".into(),
            database: true,
        };
        assert_eq!(site.store().backend_name(), keyring_backend());
        assert!(!std::ptr::eq(site.store(), db.store()));
    }
}
