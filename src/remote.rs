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

// ───────────────────────────── Local ─────────────────────────────

struct LocalFs {
    root: PathBuf,
}

impl Fs for LocalFs {
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        fs::read_dir(&self.root).map_err(|e| format!("{}: {e}", self.root.display()))?;
        let mut map = Listing::new();
        let it = WalkDir::new(&self.root)
            .min_depth(1)
            .into_iter()
            .filter_entry(|e| e.file_name() != std::ffi::OsStr::new(".git"));
        for e in it.flatten() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Ok(rel) = e.path().strip_prefix(&self.root) else {
                continue;
            };
            let Ok(md) = e.metadata() else { continue };
            map.insert(
                rel.to_path_buf(),
                (
                    md.is_dir(),
                    Meta {
                        size: md.len(),
                        modified: md.modified().ok(),
                        mode: mode_of(&md),
                    },
                ),
            );
        }
        Ok(map)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        let dir = self.root.join(rel);
        let rd = fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            out.push((name, is_dir));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        let dir = self.root.join(rel);
        let rd = fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            out.push((
                rel.join(&name),
                md.is_dir(),
                Meta {
                    size: md.len(),
                    modified: md.modified().ok(),
                    mode: mode_of(&md),
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        let p = self.root.join(rel);
        let abs = fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(abs.to_string_lossy().replace('\\', "/"))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let p = self.root.join(rel);
        let md = fs::metadata(&p).map_err(|e| e.to_string())?;
        if md.len() > max {
            return Err(too_big(max));
        }
        fs::read(&p).map_err(|e| e.to_string())
    }

    fn local_path(&self, rel: &Path) -> Option<PathBuf> {
        Some(self.root.join(rel))
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        fs::create_dir_all(self.root.join(rel)).map_err(|e| e.to_string())
    }

    fn write(&mut self, rel: &Path, data: &[u8], mtime: Option<SystemTime>) -> Result<(), String> {
        let p = self.root.join(rel);
        fs::write(&p, data).map_err(|e| format!("{}: {e}", p.display()))?;
        if let Some(t) = mtime {
            if let Ok(f) = fs::OpenOptions::new().write(true).open(&p) {
                let _ = f.set_modified(t);
            }
        }
        Ok(())
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let p = self.root.join(rel);
        fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        let p = self.root.join(rel);
        fs::remove_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let a = self.root.join(from);
        let b = self.root.join(to);
        fs::rename(&a, &b).map_err(|e| format!("{} → {}: {e}", a.display(), b.display()))
    }

    fn stat(&mut self, rel: &Path) -> FileStat {
        let Ok(md) = fs::metadata(self.root.join(rel)) else {
            return FileStat::default();
        };
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            Some(md.permissions().mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let mode = None;
        FileStat {
            size: md.len(),
            modified: md.modified().ok(),
            mode,
        }
    }

    fn is_remote(&self) -> bool {
        false
    }
}

// ───────────────────────────── Rama de git (solo lectura) ─────────────────────────────

struct GitFs {
    repo: Repository,
    tree: Oid,
    time: Option<SystemTime>,
}

fn connect_git(dir: &Path, branch: &str) -> Result<GitFs, String> {
    let repo = Repository::discover(dir).map_err(|e| format!("git: {e}"))?;
    let wd = repo
        .workdir()
        .ok_or("El repositorio no tiene carpeta de trabajo")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let base = dir.canonicalize().map_err(|e| e.to_string())?;
    let sub = base
        .strip_prefix(&wd)
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    let (tree, time) = {
        let b = repo
            .find_branch(branch, BranchType::Local)
            .map_err(|e| format!("Rama «{branch}»: {e}"))?;
        let commit = b.get().peel_to_commit().map_err(|e| e.to_string())?;
        let time = UNIX_EPOCH + Duration::from_secs(commit.time().seconds().max(0) as u64);
        let root = commit.tree().map_err(|e| e.to_string())?;
        let id = if sub.as_os_str().is_empty() {
            root.id()
        } else {
            root.get_path(&sub)
                .map_err(|_| format!("La carpeta no existe en la rama «{branch}»"))?
                .id()
        };
        (id, time)
    };
    Ok(GitFs {
        repo,
        tree,
        time: Some(time),
    })
}

impl Fs for GitFs {
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        let tree = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let mut out = Listing::new();
        let (repo, time) = (&self.repo, self.time);
        let _ = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if cancelled(cancel) {
                return TreeWalkResult::Abort;
            }
            let Some(name) = entry.name() else {
                return TreeWalkResult::Ok;
            };
            let rel = PathBuf::from(root).join(name);
            match entry.kind() {
                Some(ObjectType::Tree) => {
                    let mode = Some((entry.filemode() as u32) & 0o777);
                    out.insert(
                        rel,
                        (
                            true,
                            Meta {
                                size: 0,
                                modified: time,
                                mode,
                            },
                        ),
                    );
                }
                Some(ObjectType::Blob) => {
                    let size = repo
                        .find_blob(entry.id())
                        .map(|b| b.size() as u64)
                        .unwrap_or(0);
                    let mode = Some((entry.filemode() as u32) & 0o777);
                    out.insert(
                        rel,
                        (
                            false,
                            Meta {
                                size,
                                modified: time,
                                mode,
                            },
                        ),
                    );
                }
                _ => {}
            }
            TreeWalkResult::Ok
        });
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        Ok(out)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let root = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let tree = if rel.as_os_str().is_empty() {
            root
        } else {
            let entry = root.get_path(rel).map_err(|e| e.to_string())?;
            self.repo.find_tree(entry.id()).map_err(|e| e.to_string())?
        };
        let mut out = Vec::new();
        for entry in tree.iter() {
            let Some(name) = entry.name() else { continue };
            if name == ".git" {
                continue;
            }
            out.push((name.to_string(), entry.kind() == Some(ObjectType::Tree)));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let root = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let tree = if rel.as_os_str().is_empty() {
            root
        } else {
            let entry = root.get_path(rel).map_err(|e| e.to_string())?;
            self.repo.find_tree(entry.id()).map_err(|e| e.to_string())?
        };
        let mut out = Vec::new();
        for entry in tree.iter() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Some(name) = entry.name() else { continue };
            if name == ".git" {
                continue;
            }
            let is_dir = entry.kind() == Some(ObjectType::Tree);
            let size = if is_dir {
                0
            } else {
                self.repo
                    .find_blob(entry.id())
                    .map(|b| b.size() as u64)
                    .unwrap_or(0)
            };
            let mode = Some((entry.filemode() as u32) & 0o777);
            out.push((
                rel.join(name),
                is_dir,
                Meta {
                    size,
                    modified: self.time,
                    mode,
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        Ok(rel.to_string_lossy().replace('\\', "/"))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let tree = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let entry = tree.get_path(rel).map_err(|e| e.to_string())?;
        let blob = self.repo.find_blob(entry.id()).map_err(|e| e.to_string())?;
        if blob.size() as u64 > max {
            return Err(too_big(max));
        }
        Ok(blob.content().to_vec())
    }

    fn mkdir_all(&mut self, _rel: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn write(
        &mut self,
        _rel: &Path,
        _data: &[u8],
        _mtime: Option<SystemTime>,
    ) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn remove_file(&mut self, _rel: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn remove_dir(&mut self, _rel: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn rename(&mut self, _from: &Path, _to: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn stat(&mut self, rel: &Path) -> FileStat {
        let mode = self
            .repo
            .find_tree(self.tree)
            .ok()
            .and_then(|t| t.get_path(rel).ok().map(|e| (e.filemode() as u32) & 0o777));
        FileStat {
            size: 0,
            modified: self.time,
            mode,
        }
    }

    fn is_remote(&self) -> bool {
        false
    }

    fn has_real_mtime(&self) -> bool {
        false
    }
}

// ───────────────────────────── SFTP ─────────────────────────────

struct SftpFs {
    _sess: Session,
    sftp: Sftp,
    root: String,
}

/// Marca interna para que la interfaz pueda ofrecer «actualizar la clave».
pub const HOST_KEY_MISMATCH: &str = "HOSTKEY_MISMATCH";

fn host_key_entry(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

fn host_key_mismatch_error(host: &str, port: u16, path: Option<&Path>) -> String {
    let location = path
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "el archivo known_hosts".to_string());
    format!(
        "{HOST_KEY_MISMATCH}|{host}|{port}|La clave del host «{host}» no coincide con la guardada en {location}. Si el servidor se reinstaló o cambió su clave, actualízala de forma explícita y vuelve a conectar. Si no esperabas este cambio, cancela y verifica el servidor."
    )
}

/// Extrae el host, el puerto y el mensaje visible de un error de clave cambiada.
pub fn parse_host_key_mismatch(error: &str) -> Option<(String, u16, String)> {
    let (_, rest) = error.split_once(HOST_KEY_MISMATCH)?;
    let rest = rest.strip_prefix('|')?;
    let mut parts = rest.splitn(3, '|');
    let host = parts.next()?.to_string();
    let port = parts.next()?.parse().ok()?;
    let message = parts.next()?.to_string();
    Some((host, port, message))
}

/// Borra de `known_hosts` la clave guardada para un host. La siguiente conexión
/// lo verá como desconocido y guardará la clave actual (tras confirmación del
/// usuario desde la interfaz).
pub fn forget_host_key(host: &str, port: u16) -> Result<(), String> {
    let Some(path) = known_hosts_path() else {
        return Ok(());
    };
    forget_host_key_at(&path, host, port)
}

fn forget_host_key_at(path: &Path, host: &str, port: u16) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let text =
        fs::read_to_string(path).map_err(|e| format!("No se pudo leer {}: {e}", path.display()))?;
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let plain = host.to_ascii_lowercase();
    let with_port = format!("[{}]:{port}", host.to_ascii_lowercase());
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
            if normalized == plain || normalized == with_port {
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
        return Err(format!(
            "No se encontró una clave guardada para «{host}» en {}.",
            path.display()
        ));
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(path, out).map_err(|e| format!("No se pudo actualizar {}: {e}", path.display()))
}

fn verify_host(sess: &Session, host: &str, port: u16) -> Result<(), String> {
    let (key, ktype) = sess
        .host_key()
        .ok_or("El servidor no envió su clave de host")?;
    let mut kh = sess
        .known_hosts()
        .map_err(|e| format!("known_hosts: {e}"))?;
    let path = known_hosts_path();
    let read_ok = match &path {
        Some(p) if p.exists() => kh.read_file(p, KnownHostFileKind::OpenSSH).is_ok(),
        Some(_) => true,
        None => false,
    };
    match kh.check_port(host, port, key) {
        CheckResult::Match => Ok(()),
        CheckResult::Mismatch => Err(host_key_mismatch_error(host, port, path.as_deref())),
        CheckResult::NotFound => {
            // Primera conexión: se confía y se recuerda (como StrictHostKeyChecking=accept-new).
            kh.add(&host_key_entry(host, port), key, "cotejo", ktype.into())
                .map_err(|e| format!("known_hosts: {e}"))?;
            if let (Some(p), true) = (&path, read_ok) {
                if let Some(dir) = p.parent() {
                    let _ = fs::create_dir_all(dir);
                }
                let _ = kh.write_file(p, KnownHostFileKind::OpenSSH);
            }
            Ok(())
        }
        CheckResult::Failure => Err("No se pudo verificar la clave del host".into()),
    }
}

fn connect_sftp(c: &ConnInfo) -> Result<SftpFs, String> {
    let addr = resolve(&c.host, c.port)?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15))
        .map_err(|e| format!("No se pudo conectar a {}:{}: {e}", c.host, c.port))?;
    let mut sess = Session::new().map_err(|e| format!("SSH: {e}"))?;
    sess.set_tcp_stream(tcp);
    sess.set_timeout(60_000);
    sess.handshake()
        .map_err(|e| format!("Handshake SSH: {e}"))?;
    verify_host(&sess, &c.host, c.port)?;

    match c.auth {
        Auth::Password => sess.userauth_password(&c.user, &c.password),
        Auth::Key => {
            let pass = if c.passphrase.is_empty() {
                None
            } else {
                Some(c.passphrase.as_str())
            };
            sess.userauth_pubkey_file(&c.user, None, &expand(&c.key_path), pass)
        }
        Auth::Agent => sess.userauth_agent(&c.user),
    }
    .map_err(|e| format!("Autenticación fallida: {e}"))?;
    if !sess.authenticated() {
        return Err("Autenticación fallida".into());
    }
    // Después del handshake y la autenticación: configurarlo antes corrompe el
    // intercambio de claves de libssh2.
    sess.set_keepalive(true, 30);
    let sftp = sess.sftp().map_err(|e| format!("SFTP: {e}"))?;
    Ok(SftpFs {
        _sess: sess,
        sftp,
        root: c.remote_path.trim().to_string(),
    })
}

fn list_sftp(
    sftp: &Sftp,
    root: &str,
    dir: &Path,
    out: &mut Listing,
    top: bool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancelled(cancel) {
        return Err(CANCELLED.into());
    }
    let abs = rjoin(root, dir);
    let items = match sftp.readdir(Path::new(&abs)) {
        Ok(i) => i,
        Err(e) if top => return Err(format!("{abs}: {e}")),
        Err(_) => return Ok(()), // subcarpeta sin permisos: se omite
    };
    for (p, st) in items {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if name == "." || name == ".." || name == ".git" {
            continue;
        }
        let rel = dir.join(&name);
        let is_dir = st.is_dir();
        out.insert(
            rel.clone(),
            (
                is_dir,
                Meta {
                    size: st.size.unwrap_or(0),
                    modified: st.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
                    mode: st.perm.map(|m| m & 0o7777),
                },
            ),
        );
        if is_dir {
            list_sftp(sftp, root, &rel, out, false, cancel)?;
        }
    }
    Ok(())
}

/// Borra recursivamente una carpeta remota SFTP.
fn remove_dir_sftp(sftp: &Sftp, abs: &str) -> Result<(), String> {
    let items = sftp
        .readdir(Path::new(abs))
        .map_err(|e| format!("{abs}: {e}"))?;
    for (p, st) in items {
        if st.is_dir() {
            remove_dir_sftp(sftp, &p.to_string_lossy())?;
        } else {
            sftp.unlink(&p)
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    sftp.rmdir(Path::new(abs))
        .map_err(|e| format!("{abs}: {e}"))
}

impl Fs for SftpFs {
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        let mut out = Listing::new();
        list_sftp(
            &self.sftp,
            &self.root,
            Path::new(""),
            &mut out,
            true,
            cancel,
        )?;
        Ok(out)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let abs = rjoin(&self.root, rel);
        let items = self
            .sftp
            .readdir(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for (p, st) in items {
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((name, st.is_dir()));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let abs = rjoin(&self.root, rel);
        let items = self
            .sftp
            .readdir(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for (p, st) in items {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((
                rel.join(&name),
                st.is_dir(),
                Meta {
                    size: st.size.unwrap_or(0),
                    modified: st.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
                    mode: st.perm.map(|m| m & 0o7777),
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        let abs = rjoin(&self.root, rel);
        let p = self
            .sftp
            .realpath(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        Ok(normalize_remote(&p.to_string_lossy()))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let abs = rjoin(&self.root, rel);
        let mut f = self
            .sftp
            .open(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut buf = Vec::new();
        Read::take(&mut f, max + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        if buf.len() as u64 > max {
            return Err(too_big(max));
        }
        Ok(buf)
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        let mut cur = PathBuf::new();
        for c in rel.components() {
            cur.push(c);
            let abs = rjoin(&self.root, &cur);
            if self.sftp.stat(Path::new(&abs)).is_ok() {
                continue;
            }
            self.sftp
                .mkdir(Path::new(&abs), 0o755)
                .map_err(|e| format!("No se pudo crear {abs}: {e}"))?;
        }
        Ok(())
    }

    fn write(&mut self, rel: &Path, data: &[u8], _mtime: Option<SystemTime>) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        let mut f = self
            .sftp
            .create(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        f.write_all(data).map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        self.sftp
            .unlink(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        remove_dir_sftp(&self.sftp, &abs)
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let a = rjoin(&self.root, from);
        let b = rjoin(&self.root, to);
        self.sftp
            .rename(Path::new(&a), Path::new(&b), None)
            .map_err(|e| format!("{a} → {b}: {e}"))
    }

    fn stat(&mut self, rel: &Path) -> FileStat {
        let abs = rjoin(&self.root, rel);
        match self.sftp.stat(Path::new(&abs)) {
            Ok(st) => FileStat {
                size: st.size.unwrap_or(0),
                modified: st.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
                mode: st.perm.map(|m| m & 0o7777),
            },
            Err(_) => FileStat::default(),
        }
    }
}

// ───────────────────────────── FTP ─────────────────────────────

struct FtpFs {
    ftp: FtpStream,
    root: String,
}

fn connect_ftp(c: &ConnInfo) -> Result<FtpFs, String> {
    let addr = resolve(&c.host, c.port)?;
    let mut ftp = FtpStream::connect_timeout(addr, Duration::from_secs(15))
        .map_err(|e| format!("No se pudo conectar a {}:{}: {e}", c.host, c.port))?;
    let (user, pass) = if c.user.is_empty() {
        ("anonymous", "anonymous@")
    } else {
        (c.user.as_str(), c.password.as_str())
    };
    ftp.login(user, pass)
        .map_err(|e| format!("Autenticación FTP fallida: {e}"))?;
    ftp.transfer_type(FileType::Binary)
        .map_err(|e| format!("FTP (modo binario): {e}"))?;
    Ok(FtpFs {
        ftp,
        root: c.remote_path.trim().to_string(),
    })
}

fn list_ftp(
    ftp: &mut FtpStream,
    root: &str,
    dir: &Path,
    out: &mut Listing,
    top: bool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancelled(cancel) {
        return Err(CANCELLED.into());
    }
    let abs = rjoin(root, dir);
    let lines = match ftp.list(Some(abs.as_str())) {
        Ok(l) => l,
        Err(e) if top => return Err(format!("{abs}: {e}")),
        Err(_) => return Ok(()),
    };
    for line in lines {
        let Ok(f) = FtpEntry::try_from(line.as_str()) else {
            continue;
        };
        let name = f.name().to_string();
        if name == "." || name == ".." || name == ".git" {
            continue;
        }
        let rel = dir.join(&name);
        let is_dir = f.is_directory();
        out.insert(
            rel.clone(),
            (
                is_dir,
                Meta {
                    size: f.size() as u64,
                    modified: Some(f.modified()),
                    mode: None,
                },
            ),
        );
        if is_dir {
            list_ftp(ftp, root, &rel, out, false, cancel)?;
        }
    }
    Ok(())
}

/// Borra recursivamente una carpeta remota FTP.
fn remove_dir_ftp(ftp: &mut FtpStream, abs: &str) -> Result<(), String> {
    let lines = ftp.list(Some(abs)).map_err(|e| format!("{abs}: {e}"))?;
    for line in lines {
        let Ok(f) = FtpEntry::try_from(line.as_str()) else {
            continue;
        };
        let name = f.name().to_string();
        if name == "." || name == ".." {
            continue;
        }
        let child = rjoin(abs, Path::new(&name));
        if f.is_directory() {
            remove_dir_ftp(ftp, &child)?;
        } else {
            ftp.rm(child.as_str())
                .map_err(|e| format!("{child}: {e}"))?;
        }
    }
    ftp.rmdir(abs).map_err(|e| format!("{abs}: {e}"))
}

impl Fs for FtpFs {
    fn mtime_tolerance(&self) -> u64 {
        120
    }

    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        let mut out = Listing::new();
        list_ftp(
            &mut self.ftp,
            &self.root,
            Path::new(""),
            &mut out,
            true,
            cancel,
        )?;
        Ok(out)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let abs = rjoin(&self.root, rel);
        let lines = self
            .ftp
            .list(Some(abs.as_str()))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for line in lines {
            let Ok(f) = FtpEntry::try_from(line.as_str()) else {
                continue;
            };
            let name = f.name().to_string();
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((name, f.is_directory()));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let abs = rjoin(&self.root, rel);
        let lines = self
            .ftp
            .list(Some(abs.as_str()))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for line in lines {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Ok(f) = FtpEntry::try_from(line.as_str()) else {
                continue;
            };
            let name = f.name().to_string();
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((
                rel.join(&name),
                f.is_directory(),
                Meta {
                    size: f.size() as u64,
                    modified: Some(f.modified()),
                    mode: None,
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        // FTP no ofrece realpath portable: la carpeta de inicio es `PWD`; si la
        // raíz configurada es relativa, se une a esa carpeta de inicio.
        let root = self.root.trim();
        let abs = if root.is_empty() {
            self.ftp.pwd().map_err(|e| format!("PWD: {e}"))?
        } else if root.starts_with('/') {
            root.to_string()
        } else {
            let pwd = self.ftp.pwd().map_err(|e| format!("PWD: {e}"))?;
            rjoin(&pwd, Path::new(root))
        };
        let abs = if rel.as_os_str().is_empty() {
            abs
        } else {
            rjoin(&abs, rel)
        };
        Ok(normalize_remote(&abs))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let abs = rjoin(&self.root, rel);
        let cur = self
            .ftp
            .retr_as_buffer(&abs)
            .map_err(|e| format!("{abs}: {e}"))?;
        let v = cur.into_inner();
        if v.len() as u64 > max {
            return Err(too_big(max));
        }
        Ok(v)
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        let mut cur = PathBuf::new();
        for c in rel.components() {
            cur.push(c);
            let abs = rjoin(&self.root, &cur);
            // Si ya existe, el servidor responde con error: se ignora.
            // Un fallo real aparecerá al escribir el archivo.
            let _ = self.ftp.mkdir(abs.as_str());
        }
        Ok(())
    }

    fn write(&mut self, rel: &Path, data: &[u8], _mtime: Option<SystemTime>) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        let mut cur = std::io::Cursor::new(data);
        self.ftp
            .put_file(abs.as_str(), &mut cur)
            .map(|_| ())
            .map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        self.ftp.rm(abs.as_str()).map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        remove_dir_ftp(&mut self.ftp, &abs)
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let a = rjoin(&self.root, from);
        let b = rjoin(&self.root, to);
        self.ftp
            .rename(a.as_str(), b.as_str())
            .map_err(|e| format!("{a} → {b}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "mirror-mirror-remote-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn renombra_y_borra_carpetas_locales() {
        let dir = tmpdir("gestion");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/a.txt"), b"hola").unwrap();
        let mut f = LocalFs { root: dir.clone() };

        f.rename(Path::new("sub"), Path::new("renombrada")).unwrap();
        assert!(dir.join("renombrada/a.txt").exists());
        assert!(!dir.join("sub").exists());

        f.remove_dir(Path::new("renombrada")).unwrap();
        assert!(!dir.join("renombrada").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn listado_de_un_nivel_para_el_explorador() {
        let dir = tmpdir("explorador");
        fs::create_dir_all(dir.join("zeta")).unwrap();
        fs::create_dir_all(dir.join("Alfa")).unwrap();
        fs::write(dir.join("nota.txt"), b"x").unwrap();
        let mut f = LocalFs { root: dir.clone() };

        let cancel = AtomicBool::new(false);
        let rows = f.list_dir(Path::new(""), &cancel).unwrap();
        // Carpetas primero (ordenadas sin distinguir mayúsculas), luego archivos.
        assert_eq!(
            rows,
            vec![
                ("Alfa".to_string(), true),
                ("zeta".to_string(), true),
                ("nota.txt".to_string(), false),
            ]
        );

        // Solo el contenido inmediato de una subcarpeta.
        fs::create_dir_all(dir.join("Alfa/hija")).unwrap();
        let rows = f.list_dir(Path::new("Alfa"), &cancel).unwrap();
        assert_eq!(rows, vec![("hija".to_string(), true)]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn listado_diferido_solo_carga_un_nivel() {
        let dir = tmpdir("lazy");
        fs::create_dir_all(dir.join("padre/hija")).unwrap();
        fs::write(dir.join("padre/hija/fondo.txt"), b"x").unwrap();
        fs::write(dir.join("raiz.txt"), b"hola").unwrap();
        let mut f = LocalFs { root: dir.clone() };

        let cancel = AtomicBool::new(false);
        let raiz = f.list_children(Path::new(""), &cancel).unwrap();
        // La raíz solo devuelve el primer nivel, no el contenido de «padre».
        let nombres: Vec<_> = raiz
            .iter()
            .map(|(p, _, _)| p.to_string_lossy().to_string())
            .collect();
        assert_eq!(nombres, vec!["padre", "raiz.txt"]);
        assert!(raiz
            .iter()
            .all(|(p, _, _)| p != Path::new("padre/hija/fondo.txt")));

        // Al desplegar «padre» se cargan sus hijos inmediatos con metadatos.
        let hijos = f.list_children(Path::new("padre"), &cancel).unwrap();
        assert_eq!(hijos.len(), 1);
        assert_eq!(hijos[0].0, PathBuf::from("padre/hija"));
        assert!(hijos[0].1, "hija debe ser carpeta");

        let archivo = f.list_children(Path::new("padre/hija"), &cancel).unwrap();
        assert_eq!(archivo.len(), 1);
        assert_eq!(archivo[0].0, PathBuf::from("padre/hija/fondo.txt"));
        assert_eq!(archivo[0].2.size, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ruta_real_permite_subir_hasta_la_raiz() {
        let dir = tmpdir("ruta-real");
        fs::create_dir_all(dir.join("a/b")).unwrap();
        let mut f = LocalFs {
            root: dir.join("a/b"),
        };

        let abs = f.real_dir(Path::new("")).unwrap();
        assert!(abs.ends_with("/a/b"), "ruta real inesperada: {abs}");

        // Normalización de rutas remotas.
        assert_eq!(normalize_remote("/home/usuario/"), "/home/usuario");
        assert_eq!(normalize_remote("/"), "/");
        assert_eq!(normalize_remote(""), "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detecta_el_error_de_clave_de_host_cambiada() {
        let error = format!("Izquierda: {HOST_KEY_MISMATCH}|servidor.local|2222|La clave cambió");
        let (host, port, message) = parse_host_key_mismatch(&error).unwrap();
        assert_eq!(host, "servidor.local");
        assert_eq!(port, 2222);
        assert_eq!(message, "La clave cambió");
    }

    #[test]
    fn olvida_la_clave_guardada_de_un_host() {
        let dir = tmpdir("known-hosts");
        let path = dir.join("known_hosts");
        fs::write(
            &path,
            "servidor.local ssh-ed25519 AAAA\n[servidor.local]:2222 ssh-ed25519 BBBB\notro.local ssh-ed25519 CCCC\nservidor.local,alias.local ssh-ed25519 DDDD\n",
        )
        .unwrap();

        // El puerto 22 solo borra la entrada sin puerto.
        forget_host_key_at(&path, "servidor.local", 22).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.lines().any(|l| l.starts_with("servidor.local ")));
        assert!(text.contains("[servidor.local]:2222"));
        assert!(text.contains("otro.local"));

        // El puerto explícito borra la entrada con corchetes.
        forget_host_key_at(&path, "servidor.local", 2222).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("servidor.local"));
        assert!(text.contains("otro.local"));
        assert!(text.contains("alias.local ssh-ed25519 DDDD"));

        let _ = fs::remove_dir_all(&dir);
    }
}
