//! Política común de verificación de claves de host SSH.
//!
//! La usan **por igual** el comparador de carpetas por SFTP (`remote::sftp`) y
//! el túnel SSH de Database Compare (`db::connection`), de modo que ambos
//! aplican las mismas reglas:
//!
//! - Clave conocida y coincidente → se conecta.
//! - Clave conocida **distinta** → se rechaza (nunca se sustituye en silencio).
//! - Clave **desconocida** → se devuelve la huella SHA-256 y se exige
//!   confirmación explícita del usuario. La clave solo se guarda después de
//!   que el usuario aprueba esa huella concreta.
//! - Los errores de lectura o escritura de `known_hosts` se informan; no se
//!   ignoran ni se degrada a «confiar por defecto».
//!
//! La confirmación es asíncrona: la conexión se intenta en un hilo de fondo,
//! devuelve [`HostKeyFailure::NeedsApproval`] y la interfaz muestra la huella.
//! Al aprobar, la interfaz llama a [`approve`] y reintenta la conexión; la
//! aprobación queda vinculada a la huella exacta, así que un servidor que
//! presente otra clave distinta no se beneficia de ella.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;
use ssh2::{CheckResult, HashType, HostKeyType, KnownHostFileKind, Session};

use crate::fsio;

/// Marca de error para una clave de host que cambió respecto a la guardada.
pub const HOST_KEY_MISMATCH: &str = "HOSTKEY_MISMATCH";
/// Marca de error para una clave de host desconocida que requiere aprobación.
pub const HOST_KEY_APPROVAL: &str = "HOSTKEY_APPROVAL";

/// Clave de host presentada por el servidor, con su huella legible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyInfo {
    pub host: String,
    pub port: u16,
    /// Tipo de clave (`ssh-ed25519`, `ssh-rsa`, `ecdsa-sha2-nistp256`…).
    pub key_type: String,
    /// Huella SHA-256 en formato OpenSSH (`SHA256:…`, base64 sin relleno).
    pub fingerprint: String,
}

impl HostKeyInfo {
    /// Texto que se muestra al usuario para que decida si confía.
    pub fn prompt_message(&self) -> String {
        crate::trf!(
            "El servidor «{}» (puerto {}) presentó una clave {} que no está en known_hosts. \
             Huella SHA-256: {}. Comprueba que coincide con la del servidor antes de confiar.",
            _0 = self.host,
            _1 = self.port,
            _2 = self.key_type,
            _3 = self.fingerprint
        )
    }
}

/// Aprobación explícita del usuario para una huella concreta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyApproval {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
}

/// Aprobaciones concedidas en este proceso. Nunca se persisten en disco.
static APPROVED: Mutex<Option<HashSet<(String, u16, String)>>> = Mutex::new(None);

/// Registra que el usuario aprobó **esta** huella para este host y puerto.
pub fn approve(info: &HostKeyInfo) {
    let key = (
        info.host.to_ascii_lowercase(),
        info.port,
        info.fingerprint.clone(),
    );
    if let Ok(mut guard) = APPROVED.lock() {
        guard.get_or_insert_with(HashSet::new).insert(key);
    }
}

/// `true` si el usuario aprobó exactamente esta huella.
pub fn is_approved(host: &str, port: u16, fingerprint: &str) -> bool {
    let key = (host.to_ascii_lowercase(), port, fingerprint.to_string());
    APPROVED
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|set| set.contains(&key)))
        .unwrap_or(false)
}

/// Resultado de verificar la clave de host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKeyFailure {
    /// Clave desconocida: la interfaz debe pedir confirmación.
    NeedsApproval(HostKeyInfo),
    /// La clave no coincide con la guardada: se rechaza la conexión.
    Mismatch(HostKeyInfo),
    /// Error de SSH o de lectura/escritura de `known_hosts`.
    Error(String),
}

impl HostKeyFailure {
    /// Mensaje transportable por los canales de error existentes (`String`).
    ///
    /// Los casos accionables llevan una marca para que la interfaz los
    /// reconozca sin depender del texto legible.
    pub fn message(&self) -> String {
        match self {
            HostKeyFailure::NeedsApproval(info) => format!(
                "{HOST_KEY_APPROVAL}|{}|{}|{}|{}",
                info.host, info.port, info.key_type, info.fingerprint
            ),
            HostKeyFailure::Mismatch(info) => format!(
                "{HOST_KEY_MISMATCH}|{}|{}|{}",
                info.host,
                info.port,
                crate::trf!(
                    "La clave del host «{}» no coincide con la guardada en {}. Si el servidor se reinstaló o cambió su clave, actualízala de forma explícita y vuelve a conectar. Si no esperabas este cambio, cancela y verifica el servidor.",
                    _0 = info.host,
                    _1 = known_hosts_location()
                )
            ),
            HostKeyFailure::Error(text) => text.clone(),
        }
    }
}

/// Extrae el host, el puerto y el mensaje de un error de clave cambiada.
pub fn parse_host_key_mismatch(error: &str) -> Option<(String, u16, String)> {
    let (_, rest) = error.split_once(HOST_KEY_MISMATCH)?;
    let rest = rest.strip_prefix('|')?;
    let mut parts = rest.splitn(3, '|');
    let host = parts.next()?.to_string();
    let port = parts.next()?.parse().ok()?;
    let message = parts.next()?.to_string();
    Some((host, port, message))
}

/// Extrae la clave de host que necesita aprobación de un error marcado.
pub fn parse_host_key_approval(error: &str) -> Option<HostKeyInfo> {
    let (_, rest) = error.split_once(HOST_KEY_APPROVAL)?;
    let rest = rest.strip_prefix('|')?;
    let mut parts = rest.splitn(4, '|');
    let host = parts.next()?.to_string();
    let port = parts.next()?.parse().ok()?;
    let key_type = parts.next()?.to_string();
    let fingerprint = parts.next()?.to_string();
    if fingerprint.is_empty() {
        return None;
    }
    Some(HostKeyInfo {
        host,
        port,
        key_type,
        fingerprint,
    })
}

/// Verifica la clave de host de una sesión SSH ya negociada.
///
/// Solo guarda la clave en `known_hosts` cuando el usuario aprobó la huella.
pub fn verify(session: &Session, host: &str, port: u16) -> Result<(), HostKeyFailure> {
    let (key, key_type) = session.host_key().ok_or_else(|| {
        HostKeyFailure::Error(crate::i18n::tr("El servidor no envió su clave de host").to_string())
    })?;
    let fingerprint = fingerprint_of(session).ok_or_else(|| {
        HostKeyFailure::Error(
            crate::i18n::tr("No se pudo calcular la huella SHA-256 de la clave del host").to_string(),
        )
    })?;
    let info = HostKeyInfo {
        host: host.to_string(),
        port,
        key_type: key_type_name(key_type).to_string(),
        fingerprint,
    };

    let mut known_hosts = session
        .known_hosts()
        .map_err(|error| HostKeyFailure::Error(crate::trf!("known_hosts: {error}", error = error)))?;
    let path = known_hosts_path().ok_or_else(|| {
        HostKeyFailure::Error(
            crate::i18n::tr("No se pudo determinar la carpeta del usuario para leer known_hosts").to_string(),
        )
    })?;
    if path.exists() {
        // Un error de lectura no se ignora: sin el archivo no se puede saber
        // si la clave ya era conocida, y confiar por defecto sería inseguro.
        known_hosts
            .read_file(&path, KnownHostFileKind::OpenSSH)
            .map_err(|error| {
                HostKeyFailure::Error(crate::trf!("No se pudo leer {}: {error}", _0 = path.display(), error = error))
            })?;
    }

    match known_hosts.check_port(host, port, key) {
        CheckResult::Match => Ok(()),
        CheckResult::Mismatch => Err(HostKeyFailure::Mismatch(info)),
        CheckResult::NotFound => {
            if !is_approved(host, port, &info.fingerprint) {
                return Err(HostKeyFailure::NeedsApproval(info));
            }
            remember(&mut known_hosts, &path, host, port, key, key_type)
        }
        CheckResult::Failure => Err(HostKeyFailure::Error(
            crate::i18n::tr("No se pudo verificar la clave del host").to_string(),
        )),
    }
}

/// Añade la clave aprobada y la persiste de forma atómica.
fn remember(
    known_hosts: &mut ssh2::KnownHosts,
    path: &Path,
    host: &str,
    port: u16,
    key: &[u8],
    key_type: HostKeyType,
) -> Result<(), HostKeyFailure> {
    known_hosts
        .add(
            &host_entry(host, port),
            key,
            "mirror-mirror",
            key_type.into(),
        )
        .map_err(|error| HostKeyFailure::Error(crate::trf!("known_hosts: {error}", error = error)))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| {
            HostKeyFailure::Error(crate::trf!("No se pudo crear {}: {error}", _0 = dir.display(), error = error))
        })?;
    }
    // libssh2 escribe el archivo completo: se escribe a un temporal hermano y
    // se renombra, para no dejar known_hosts a medias si algo falla.
    let temp = fsio::temp_sibling(path);
    known_hosts
        .write_file(&temp, KnownHostFileKind::OpenSSH)
        .map_err(|error| {
            fsio::discard_temp(&temp);
            HostKeyFailure::Error(crate::trf!("No se pudo escribir {}: {error}", _0 = temp.display(), error = error))
        })?;
    fsio::rename_atomic(&temp, path).map_err(|error| {
        fsio::discard_temp(&temp);
        HostKeyFailure::Error(error)
    })
}

/// Huella SHA-256 de la clave de host, en formato OpenSSH.
fn fingerprint_of(session: &Session) -> Option<String> {
    let digest = session.host_key_hash(HashType::Sha256)?;
    Some(format!("SHA256:{}", STANDARD_NO_PAD.encode(digest)))
}

fn key_type_name(key_type: HostKeyType) -> &'static str {
    match key_type {
        HostKeyType::Rsa => "ssh-rsa",
        HostKeyType::Dss => "ssh-dss",
        HostKeyType::Ecdsa256 => "ecdsa-sha2-nistp256",
        HostKeyType::Ecdsa384 => "ecdsa-sha2-nistp384",
        HostKeyType::Ecdsa521 => "ecdsa-sha2-nistp521",
        HostKeyType::Ed25519 => "ssh-ed25519",
        HostKeyType::Unknown => "desconocido",
    }
}

/// Entrada de `known_hosts` para un host y puerto, como la escribe OpenSSH.
pub fn host_entry(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

fn known_hosts_location() -> String {
    known_hosts_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| crate::i18n::tr("el archivo known_hosts").to_string())
}

/// Ruta de `known_hosts` del usuario.
pub fn known_hosts_path() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

/// Borra la clave guardada de un host. La siguiente conexión volverá a pedir
/// aprobación explícita (no se confía en la clave nueva automáticamente).
pub fn forget_host_key(host: &str, port: u16) -> Result<(), String> {
    let Some(path) = known_hosts_path() else {
        return Ok(());
    };
    forget_host_key_at(&path, host, port)
}

/// Variante con ruta explícita, usada por las pruebas.
pub fn forget_host_key_at(path: &Path, host: &str, port: u16) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let text =
        fs::read_to_string(path).map_err(|e| crate::trf!("No se pudo leer {}: {e}", _0 = path.display(), e = e))?;
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let plain = host.to_ascii_lowercase();
    let with_port = format!("[{plain}]:{port}");
    let mut out = String::with_capacity(text.len());
    let mut removed = 0usize;

    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push_str(line);
            out.push_str(eol);
            continue;
        }
        // OpenSSH: "host[,host...] tipo clave [comentario]".
        let Some((hosts, rest)) = trimmed.split_once([' ', '\t']) else {
            out.push_str(line);
            out.push_str(eol);
            continue;
        };
        let mut kept = Vec::new();
        let mut changed = false;
        for name in hosts.split(',') {
            let name = name.trim();
            let normalized = name.to_ascii_lowercase();
            // La entrada sin corchetes es la del puerto 22; al olvidar otro
            // puerto no se debe borrar también la clave del 22.
            if normalized == with_port || (port == 22 && normalized == plain) {
                changed = true;
            } else if !name.is_empty() {
                kept.push(name);
            }
        }
        if changed {
            removed += 1;
            if !kept.is_empty() {
                out.push_str(&kept.join(","));
                out.push(' ');
                out.push_str(rest.trim_start());
                out.push_str(eol);
            }
        } else {
            out.push_str(line);
            out.push_str(eol);
        }
    }

    if removed == 0 {
        return Err(crate::trf!(
            "No se encontró una clave guardada para «{host}» en {}.",
            host = host,
            _0 = path.display()
        ));
    }
    fsio::write_atomic_private(path, out.as_bytes())
}

/// Carpeta de inicio del usuario. En Windows se prefiere `USERPROFILE` porque
/// `HOME` puede venir de Git Bash/MSYS con una ruta tipo `/c/Users/...`, que no
/// es la misma que usa OpenSSH para `~/.ssh/known_hosts`.
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let raw = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
            .or_else(
                || match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
                    (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
                        let mut full = drive;
                        full.push(path);
                        Some(full)
                    }
                    _ => None,
                },
            );
        return raw.map(|p| normalize_windows_home(PathBuf::from(p)));
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

/// Convierte una ruta de Git Bash (`/c/Users/...`) en una ruta de Windows.
#[cfg(windows)]
pub fn normalize_windows_home(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        let rest = text[3..].replace('/', "\\");
        return PathBuf::from(format!("{drive}:\\{rest}"));
    }
    path
}

/// Expande `~` y `~/` (o `~\`) al directorio personal, como hacen las
/// herramientas SSH.
pub fn expand_tilde(path: &str) -> PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"));
    match rest.and_then(|rest| home_dir().map(|home| home.join(rest))) {
        Some(expanded) => expanded,
        None => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> HostKeyInfo {
        HostKeyInfo {
            host: "servidor.local".to_string(),
            port: 2222,
            key_type: "ssh-ed25519".to_string(),
            fingerprint: "SHA256:abc123".to_string(),
        }
    }

    #[test]
    fn la_aprobacion_queda_vinculada_a_la_huella_exacta() {
        let info = info();
        assert!(!is_approved(&info.host, info.port, &info.fingerprint));
        approve(&info);
        assert!(is_approved(&info.host, info.port, &info.fingerprint));
        // Otra huella del mismo host no se beneficia de la aprobación.
        assert!(!is_approved(&info.host, info.port, "SHA256:otra"));
        // Otro puerto tampoco.
        assert!(!is_approved(&info.host, 22, &info.fingerprint));
    }

    #[test]
    fn el_error_de_aprobacion_conserva_la_huella() {
        let failure = HostKeyFailure::NeedsApproval(info());
        let message = failure.message();
        let parsed = parse_host_key_approval(&message).expect("debe parsearse");
        assert_eq!(parsed, info());
        assert!(parse_host_key_mismatch(&message).is_none());
    }

    #[test]
    fn el_error_de_clave_cambiada_se_reconoce() {
        let failure = HostKeyFailure::Mismatch(info());
        let message = failure.message();
        let (host, port, text) = parse_host_key_mismatch(&message).expect("debe parsearse");
        assert_eq!(host, "servidor.local");
        assert_eq!(port, 2222);
        assert!(text.contains("no coincide"));
        assert!(parse_host_key_approval(&message).is_none());
    }

    #[test]
    fn los_marcadores_se_detectan_dentro_de_un_error_mas_largo() {
        let message = format!(
            "Izquierda: {}",
            HostKeyFailure::NeedsApproval(info()).message()
        );
        assert_eq!(parse_host_key_approval(&message), Some(info()));
    }

    #[test]
    fn la_entrada_de_known_hosts_usa_corchetes_fuera_del_puerto_22() {
        assert_eq!(host_entry("host", 22), "host");
        assert_eq!(host_entry("host", 2222), "[host]:2222");
    }

    #[test]
    fn expande_la_virgulilla() {
        let expanded = expand_tilde("~/.ssh/id_ed25519");
        if let Some(home) = home_dir() {
            assert_eq!(expanded, home.join(".ssh/id_ed25519"));
        }
        assert_eq!(
            expand_tilde("/ruta/absoluta"),
            PathBuf::from("/ruta/absoluta")
        );
    }

    #[test]
    fn olvida_la_clave_sin_tocar_las_demas() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("known_hosts");
        fs::write(
            &path,
            "servidor.local ssh-ed25519 AAAA\n[servidor.local]:2222 ssh-ed25519 BBBB\notro.local ssh-ed25519 CCCC\nservidor.local,alias.local ssh-ed25519 DDDD\n",
        )
        .expect("escribir known_hosts");

        forget_host_key_at(&path, "servidor.local", 22).expect("olvidar puerto 22");
        let text = fs::read_to_string(&path).expect("leer");
        assert!(!text.lines().any(|l| l.starts_with("servidor.local ")));
        assert!(text.contains("[servidor.local]:2222"));
        assert!(text.contains("otro.local"));

        forget_host_key_at(&path, "servidor.local", 2222).expect("olvidar puerto 2222");
        let text = fs::read_to_string(&path).expect("leer");
        assert!(!text.contains("[servidor.local]"));
        assert!(text.contains("otro.local"));
        assert!(text.contains("alias.local ssh-ed25519 DDDD"));
    }

    #[test]
    fn olvidar_un_puerto_no_borra_la_clave_del_puerto_22() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("known_hosts");
        fs::write(
            &path,
            "servidor.local ssh-ed25519 AAAA\n[servidor.local]:2222 ssh-ed25519 BBBB\n",
        )
        .expect("escribir known_hosts");

        forget_host_key_at(&path, "servidor.local", 2222).expect("olvidar puerto 2222");
        let text = fs::read_to_string(&path).expect("leer");
        assert!(text.contains("servidor.local ssh-ed25519 AAAA"));
        assert!(!text.contains("[servidor.local]:2222"));
    }
}
