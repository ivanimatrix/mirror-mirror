//! Abstracción de "origen": carpeta local, SFTP, FTP o una rama de git (solo lectura).

use crate::analysis::FileStat;
use crate::scan::Meta;
use git2::{BranchType, ObjectType, Oid, Repository, TreeWalkMode, TreeWalkResult};
use ssh2::{CheckResult, KnownHostFileKind, Session, Sftp};
use std::collections::BTreeMap;
use std::convert::TryFrom;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use suppaftp::list::File as FtpEntry;
use suppaftp::types::FileType;
use suppaftp::FtpStream;
use walkdir::WalkDir;

pub type Listing = BTreeMap<PathBuf, (bool, Meta)>;

pub const CANCELLED: &str = "Cancelado";
const READ_ONLY: &str = "Una rama de git abierta en solo lectura no se puede modificar";

fn cancelled(c: &AtomicBool) -> bool {
    c.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    Password,
    Key,
    Agent,
}

#[derive(Clone, PartialEq)]
pub struct ConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub auth: Auth,
    pub key_path: String,
    pub passphrase: String,
    pub remote_path: String,
}

#[derive(Clone, PartialEq)]
pub enum Spec {
    Local(PathBuf),
    /// Contenido de una rama local de git, de solo lectura (no toca los archivos).
    Git {
        dir: PathBuf,
        branch: String,
    },
    Sftp(ConnInfo),
    Ftp(ConnInfo),
}

impl Spec {
    /// Carpeta con repositorio git asociada (carpeta local o snapshot de rama).
    pub fn git_dir(&self) -> Option<&Path> {
        match self {
            Spec::Local(p) => Some(p),
            Spec::Git { dir, .. } => Some(dir),
            _ => None,
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Spec::Sftp(_) | Spec::Ftp(_))
    }

    /// Las ramas de git se ven en solo lectura.
    pub fn writable(&self) -> bool {
        !matches!(self, Spec::Git { .. })
    }

    /// Texto descriptivo (nunca incluye la contraseña).
    pub fn describe(&self) -> String {
        match self {
            Spec::Local(p) => p.display().to_string(),
            Spec::Git { dir, branch } => format!("{} @ {branch}", dir.display()),
            Spec::Sftp(c) => format!(
                "sftp://{}@{}:{}/{}",
                c.user,
                c.host,
                c.port,
                c.remote_path.trim_start_matches('/')
            ),
            Spec::Ftp(c) => format!(
                "ftp://{}@{}:{}/{}",
                c.user,
                c.host,
                c.port,
                c.remote_path.trim_start_matches('/')
            ),
        }
    }
}

pub trait Fs: Send {
    /// Lista recursivamente la carpeta raíz (ignora `.git`). Debe revisar `cancel`.
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String>;
    /// Lista solo el contenido inmediato de `rel` (no recursivo). Devuelve
    /// `(nombre, es_carpeta)` ordenado con las carpetas primero. Se usa para el
    /// explorador de carpetas remotas.
    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String>;
    /// Lista solo el contenido inmediato de `rel` con sus metadatos. Es la base
    /// del árbol diferido de los paneles: cada carpeta se carga al desplegarla.
    /// La implementación por defecto reutiliza `list_dir` y `stat`.
    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        let items = self.list_dir(rel, cancel)?;
        let mut out = Vec::with_capacity(items.len());
        for (name, is_dir) in items {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let path = rel.join(&name);
            let st = self.stat(&path);
            out.push((
                path,
                is_dir,
                Meta {
                    size: st.size,
                    modified: st.modified,
                    mode: st.mode,
                },
            ));
        }
        Ok(out)
    }
    /// Ruta absoluta del directorio `rel` según el servidor. Permite subir desde
    /// la carpeta de inicio (por ejemplo, el home) hasta la raíz.
    fn real_dir(&mut self, rel: &Path) -> Result<String, String>;
    /// Lee un archivo completo (error si supera `max` bytes).
    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String>;
    /// Crea la carpeta y todas las que falten por encima (no falla si ya existe).
    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String>;
    /// Escribe (crea o reemplaza) un archivo. Las carpetas padre deben existir.
    fn write(&mut self, rel: &Path, data: &[u8], mtime: Option<SystemTime>) -> Result<(), String>;
    /// Borra un archivo (solo se usa para deshacer la creación de un archivo nuevo).
    fn remove_file(&mut self, rel: &Path) -> Result<(), String>;
    /// Borra una carpeta y todo su contenido.
    fn remove_dir(&mut self, rel: &Path) -> Result<(), String>;
    /// Renombra o mueve un archivo o una carpeta dentro del origen.
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String>;
    /// Metadatos de un archivo (mejor esfuerzo: lo que el origen sepa dar).
    fn stat(&mut self, _rel: &Path) -> FileStat {
        FileStat::default()
    }
    /// Ruta local real si el origen es una carpeta local.
    fn local_path(&self, _rel: &Path) -> Option<PathBuf> {
        None
    }
    /// `true` si leer archivos implica red (lento).
    fn is_remote(&self) -> bool {
        true
    }
    /// ¿La fecha de modificación de los archivos es la real? (en una rama de git no lo es).
    fn has_real_mtime(&self) -> bool {
        true
    }
    /// Diferencia de fechas (en segundos) que se considera igual: algunos servidores
    /// solo dan la fecha con precisión de minutos.
    fn mtime_tolerance(&self) -> u64 {
        2
    }
}

pub fn connect(spec: &Spec) -> Result<Box<dyn Fs>, String> {
    Ok(match spec {
        Spec::Local(p) => Box::new(LocalFs { root: p.clone() }),
        Spec::Git { dir, branch } => Box::new(connect_git(dir, branch)?),
        Spec::Sftp(c) => Box::new(connect_sftp(c)?),
        Spec::Ftp(c) => Box::new(connect_ftp(c)?),
    })
}

// ───────────────────────────── Utilidades ─────────────────────────────

/// Permisos de un archivo local (solo en sistemas Unix).
#[cfg(unix)]
fn mode_of(md: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(md.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode_of(_md: &fs::Metadata) -> Option<u32> {
    None
}

fn too_big(max: u64) -> String {
    format!(
        "Archivo demasiado grande (>{} MB) para la vista de texto",
        max / (1024 * 1024)
    )
}

/// Carpeta de inicio del usuario. En Windows se prefiere `USERPROFILE` porque
/// `HOME` puede venir de Git Bash/MSYS con una ruta tipo `/c/Users/...`, que no
/// es la misma que usa OpenSSH para `~/.ssh/known_hosts`.
fn home() -> Option<PathBuf> {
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
fn normalize_windows_home(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        let rest = text[3..].replace('/', "\\");
        return PathBuf::from(format!("{drive}:\\{rest}"));
    }
    path
}

fn known_hosts_path() -> Option<PathBuf> {
    home().map(|h| h.join(".ssh").join("known_hosts"))
}

fn expand(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(h) = home() {
            return h.join(rest);
        }
    }
    PathBuf::from(p)
}

/// Une una raíz remota con una ruta relativa usando siempre '/'.
fn rjoin(root: &str, rel: &Path) -> String {
    let root = if root.is_empty() { "." } else { root };
    let mut s = root.trim_end_matches('/').to_string();
    let mut any = false;
    for c in rel.components() {
        s.push('/');
        s.push_str(&c.as_os_str().to_string_lossy());
        any = true;
    }
    if any {
        s
    } else {
        root.to_string()
    }
}

/// Ordena un listado de un nivel: carpetas primero, luego por nombre sin
/// distinguir mayúsculas.
fn sort_rows(rows: &mut [(String, bool)]) {
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
}

/// Ordena el contenido inmediato de una carpeta: carpetas primero, luego por
/// nombre sin distinguir mayúsculas.
fn sort_children(rows: &mut [(PathBuf, bool, Meta)]) {
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1).then_with(|| {
            let an =
                a.0.file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
            let bn =
                b.0.file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
            an.cmp(&bn)
        })
    });
}

/// Normaliza una ruta remota absoluta: sin barra final (salvo la raíz).
fn normalize_remote(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t == "/" {
        return if t.is_empty() {
            String::new()
        } else {
            "/".into()
        };
    }
    t.trim_end_matches('/').to_string()
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("No se pudo resolver «{host}»: {e}"))?
        .next()
        .ok_or_else(|| format!("No se pudo resolver «{host}»"))
}
mod ftp;
mod git;
mod local;
mod sftp;
use ftp::connect_ftp;
use git::connect_git;
use local::LocalFs;
use sftp::connect_sftp;
pub use sftp::{forget_host_key, parse_host_key_mismatch};
#[cfg(test)]
mod tests;
