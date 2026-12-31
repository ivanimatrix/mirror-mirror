#![allow(unused_imports)]
use crate::*;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Painter, Rect,
    RichText, Rounding, Sense, Stroke, Ui, Visuals,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SrcKind {
    Local,
    Sftp,
    Ftp,
}
pub(crate) fn auth_name(a: Auth) -> &'static str {
    match a {
        Auth::Password => crate::i18n::tr("Contraseña"),
        Auth::Key => crate::i18n::tr("Clave privada"),
        Auth::Agent => crate::i18n::tr("Agente SSH"),
    }
}
/// Datos que el usuario escribe para un lado. Las credenciales solo viven en memoria.
#[derive(Clone)]
pub(crate) struct SourceCfg {
    pub(crate) kind: SrcKind,
    pub(crate) path: String,
    pub(crate) host: String,
    pub(crate) port: String,
    pub(crate) user: String,
    pub(crate) password: String,
    pub(crate) auth: Auth,
    pub(crate) key_path: String,
    pub(crate) passphrase: String,
    pub(crate) remote_path: String,
    /// FTPS: usar TLS explícito (solo para FTP).
    pub(crate) secure: bool,
    /// Guardar la contraseña en el llavero del sistema junto con la sesión.
    pub(crate) remember_pw: bool,
    /// Se pone en true cuando se carga un sitio desde el desplegable; el panel
    /// se simplifica para mostrar solo el nombre del sitio cargado.
    pub(crate) site_just_loaded: bool,
    /// Nombre del sitio cargado (para mostrarlo en la etiqueta).
    pub(crate) site_name: String,
}
impl SourceCfg {
    pub(crate) fn new() -> Self {
        Self {
            kind: SrcKind::Local,
            path: String::new(),
            host: String::new(),
            port: "22".into(),
            user: String::new(),
            password: String::new(),
            auth: Auth::Password,
            key_path: "~/.ssh/id_ed25519".into(),
            passphrase: String::new(),
            remote_path: String::new(),
            secure: false,
            remember_pw: false,
            site_just_loaded: false,
            site_name: String::new(),
        }
    }

    pub(crate) fn to_spec(&self) -> Result<Spec, String> {
        if self.kind == SrcKind::Local {
            let p = PathBuf::from(self.path.trim());
            return if p.is_dir() {
                Ok(Spec::Local(p))
            } else {
                Err(crate::i18n::tr("la ruta local no es una carpeta existente").into())
            };
        }
        let host = self.host.trim().to_string();
        if host.is_empty() {
            return Err(crate::i18n::tr("falta el host").into());
        }
        let port: u16 = self
            .port
            .trim()
            .parse()
            .map_err(|_| crate::i18n::tr("puerto inválido").to_string())?;
        let info = ConnInfo {
            host,
            port,
            user: self.user.trim().to_string(),
            password: self.password.clone(),
            auth: self.auth,
            key_path: self.key_path.trim().to_string(),
            passphrase: self.passphrase.clone(),
            remote_path: self.remote_path.trim().to_string(),
            secure: self.secure,
        };
        Ok(if self.kind == SrcKind::Sftp {
            Spec::Sftp(info)
        } else {
            Spec::Ftp(info)
        })
    }

    /// Datos de un lado para guardar en una sesión (la contraseña nunca va aquí: va al llavero).
    pub(crate) fn to_profile(&self, name: &str) -> Profile {
        Profile {
            name: name.to_string(),
            kind: match self.kind {
                SrcKind::Local => "local",
                SrcKind::Sftp => "sftp",
                SrcKind::Ftp => "ftp",
            }
            .into(),
            path: self.path.clone(),
            host: self.host.clone(),
            port: self.port.clone(),
            user: self.user.clone(),
            auth: match self.auth {
                Auth::Password => "password",
                Auth::Key => "key",
                Auth::Agent => "agent",
            }
            .into(),
            key_path: self.key_path.clone(),
            remote_path: self.remote_path.clone(),
            secure: self.secure,
            remember_pw: self.remember_pw,
            last_used: None,
            group: String::new(),
            color: None,
        }
    }

    /// Secreto que corresponde a este origen (contraseña o frase de la clave).
    pub(crate) fn secret(&self) -> Option<&str> {
        match self.kind {
            SrcKind::Local => None,
            SrcKind::Ftp => Some(&self.password),
            SrcKind::Sftp => match self.auth {
                Auth::Password => Some(&self.password),
                Auth::Key => Some(&self.passphrase),
                Auth::Agent => None,
            },
        }
    }

    /// Rellena el formulario con un perfil. Si el perfil recuerda la contraseña, la
    /// lee del llavero del sistema. Devuelve un aviso si algo falló.
    pub(crate) fn apply_profile(&mut self, p: &Profile) -> Option<String> {
        self.kind = match p.kind.as_str() {
            "sftp" => SrcKind::Sftp,
            "ftp" => SrcKind::Ftp,
            _ => SrcKind::Local,
        };
        self.path = p.path.clone();
        self.host = p.host.clone();
        self.port = if p.port.is_empty() {
            "22".into()
        } else {
            p.port.clone()
        };
        self.user = p.user.clone();
        self.auth = match p.auth.as_str() {
            "key" => Auth::Key,
            "agent" => Auth::Agent,
            _ => Auth::Password,
        };
        if !p.key_path.is_empty() {
            self.key_path = p.key_path.clone();
        }
        self.remote_path = p.remote_path.clone();
        self.secure = p.secure && self.kind == SrcKind::Ftp;
        self.site_just_loaded = self.kind != SrcKind::Local;
        self.site_name = p.name.clone();
        self.password.clear();
        self.passphrase.clear();
        self.remember_pw = p.remember_pw && self.kind != SrcKind::Local;
        if !self.remember_pw {
            return None;
        }
        match profiles::load_secret(&p.name) {
            Ok(Some(s)) => {
                if self.kind == SrcKind::Sftp && self.auth == Auth::Key {
                    self.passphrase = s;
                } else {
                    self.password = s;
                }
                None
            }
            Ok(None) => Some(
                crate::i18n::tr("No hay contraseña guardada en el llavero para este perfil: escríbela de nuevo")
                    .into(),
            ),
            Err(e) => Some(crate::trf!("No se pudo leer {}: {e}", _0 = profiles::keyring_backend(), e = e)),
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum BranchAction {
    /// Ver el contenido de la rama sin tocar los archivos.
    Snapshot,
    /// `git checkout` real de la carpeta.
    Checkout,
    /// Volver a la carpeta de trabajo.
    Work,
}
#[derive(Clone)]
pub(crate) struct BranchPrompt {
    pub(crate) left: bool,
    pub(crate) branch: String,
    /// La rama pulsada es la que está activa en la carpeta de trabajo.
    pub(crate) is_head: bool,
    pub(crate) dirty: usize,
}

/// Acción elegida en la tarjeta de git de un lado.
pub(crate) enum GitCardAction {
    /// Cargar una rama en ese lado (verla o hacer checkout, según el diálogo).
    Load(String),
    /// Hacer checkout en la carpeta de trabajo de la rama que ese lado compara.
    CheckoutWorktree,
}

/// Diálogo para comparar la misma carpeta entre dos ramas de git.
#[derive(Clone)]
pub(crate) struct BranchComparePrompt {
    pub(crate) folder: String,
    pub(crate) left: String,
    pub(crate) right: String,
    pub(crate) branches: Vec<String>,
    /// Carpeta cuyas ramas están cargadas en `branches` (para recargarlas al cambiarla).
    pub(crate) loaded_folder: String,
    pub(crate) error: Option<String>,
}
/// Diálogo para guardar una sesión (nuevo nombre o "guardar como").
#[derive(Clone)]
pub(crate) struct SessionSavePrompt {
    /// Nombre propuesto para la sesión.
    pub(crate) name: String,
    /// Si es true, es "Guardar sesión como…"; si false, es "Guardar sesión" para nueva sesión.
    pub(crate) save_as: bool,
    /// Error de validación (nombre vacío, duplicado, etc.).
    pub(crate) error: Option<String>,
}

/// Diálogo de advertencia cuando la rama de destino no es HEAD.
#[derive(Clone)]
pub(crate) struct BranchMismatchPrompt {
    pub(crate) tab_id: u64,
    pub(crate) left: bool,
    pub(crate) target_branch: String,
    pub(crate) head_branch: String,
}

/// Diálogo para pedir mensaje de commit al guardar en una rama de git.
#[derive(Clone)]
pub(crate) struct SavePrompt {
    pub(crate) tab_id: u64,
    pub(crate) left: bool,
    pub(crate) target_branch: String,
    pub(crate) head_branch: String,
    pub(crate) commit_message: String,
    pub(crate) error: Option<String>,
}

// Re-export ScanResult from scan module
pub(crate) use crate::scan::ScanResult;

/// Tamaño máximo de archivo que se copia (se carga entero en memoria).
pub(crate) const COPY_MAX: u64 = 256 * 1024 * 1024;
#[derive(Clone)]
pub(crate) struct CopyItem {
    pub(crate) rel: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) mtime: Option<SystemTime>,
}
pub(crate) struct CopyPlan {
    pub(crate) from_left: bool,
    pub(crate) items: Vec<CopyItem>,
    pub(crate) new_files: usize,
    pub(crate) replaced: usize,
    pub(crate) dirs: usize,
    pub(crate) skipped: usize,
    pub(crate) bytes: u64,
    pub(crate) src: String,
    pub(crate) dst: String,
    /// Rama de git del destino, si se va a crear un commit.
    pub(crate) commit_branch: Option<String>,
    pub(crate) commit_message: String,
}
pub(crate) struct CopyReport {
    pub(crate) files: usize,
    pub(crate) dirs: usize,
    pub(crate) errors: Vec<String>,
    /// Commits creados (ramas de git de destino).
    pub(crate) commits: Vec<String>,
}
/// Lado cuyas diferencias se van a seleccionar en la tabla de carpetas.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum DiffSide {
    #[default]
    Both,
    Left,
    Right,
}
/// Una coincidencia del buscador de carpetas/archivos.
#[derive(Clone)]
pub(crate) struct SearchMatch {
    pub(crate) rel: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) left: bool,
    pub(crate) right: bool,
    /// Índice en `App::entries` cuando se busca en la tabla de comparación.
    pub(crate) entry: Option<usize>,
}
/// Estado del diálogo de búsqueda en la vista de carpetas.
pub(crate) struct SearchPrompt {
    pub(crate) query: String,
    pub(crate) last_query: String,
    pub(crate) matches: Vec<SearchMatch>,
    pub(crate) sel: usize,
    pub(crate) focus: bool,
    /// 0 = todo, 1 = carpetas, 2 = archivos.
    pub(crate) kind: u8,
    pub(crate) only_diff: bool,
    pub(crate) both: bool,
    pub(crate) exact: bool,
    /// Interpretar la consulta como expresión regular.
    pub(crate) regex: bool,
    pub(crate) last_regex: bool,
    pub(crate) last_exact: bool,
    pub(crate) regex_error: Option<String>,
    /// Diff precargado del resultado seleccionado (ruta, líneas).
    pub(crate) preview: Option<(PathBuf, Vec<PreviewLine>)>,
}
impl SearchPrompt {
    pub(crate) fn new() -> Self {
        Self {
            query: String::new(),
            last_query: String::new(),
            matches: Vec::new(),
            sel: 0,
            focus: true,
            kind: 0,
            only_diff: false,
            both: false,
            exact: false,
            regex: false,
            last_regex: false,
            last_exact: false,
            regex_error: None,
            preview: None,
        }
    }
}
/// Modo de sincronización.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SyncMode {
    #[default]
    LeftToRight,
    RightToLeft,
    Bidirectional,
}
/// Opciones de sincronización.
#[derive(Clone)]
pub(crate) struct SyncOptions {
    pub(crate) mode: SyncMode,
    pub(crate) copy_new: bool,
    pub(crate) update_modified: bool,
    pub(crate) delete_orphans: bool,
    /// Renombrar/mover en el destino cuando se detecta contenido idéntico.
    pub(crate) rename_moves: bool,
    pub(crate) exclusions: String, // Patrones glob, uno por línea
}
impl Default for SyncOptions {
    fn default() -> Self {
        // Por defecto se copian nuevos y se actualizan modificados; borrar
        // huérfanos es destructivo y queda desactivado salvo que se pida.
        Self {
            mode: SyncMode::default(),
            copy_new: true,
            update_modified: true,
            delete_orphans: false,
            rename_moves: true,
            exclusions: String::new(),
        }
    }
}
/// Plan de sincronización (resultado del dry-run).
pub(crate) struct SyncPlan {
    pub(crate) items: Vec<SyncItem>,
    pub(crate) stats: SyncStats,
    pub(crate) src_desc: String,
    pub(crate) dst_desc: String,
    pub(crate) remote: bool,
    /// Índices de las acciones seleccionadas para ejecutar.
    pub(crate) selected: BTreeSet<usize>,
    /// Modo elegido, para saber qué lados hay que confirmar al terminar.
    pub(crate) mode: SyncMode,
    pub(crate) commit_message: String,
}
/// Acción individual en un plan de sincronización.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SyncAction {
    CopyNew,  // Archivo nuevo en origen -> copiar a destino
    Update,   // Archivo modificado -> actualizar en destino
    Delete,   // Archivo solo en destino -> borrar
    Rename,   // Renombrar/mover dentro del destino
    Skip,     // Idéntico -> no hacer nada
    Conflict, // Modificado en ambos lados (bidireccional) -> requiere decisión
}
/// Elemento del plan de sincronización.
pub(crate) struct SyncItem {
    pub(crate) rel: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) action: SyncAction,
    pub(crate) left_meta: Option<Meta>,
    pub(crate) right_meta: Option<Meta>,
    /// Para copiar/actualizar: `true` = copiar de izquierda a derecha.
    /// Para borrar: `true` = borrar del lado izquierdo.
    pub(crate) from_left: bool,
    /// Para `Rename`: ruta actual dentro del destino.
    pub(crate) rename_from: Option<PathBuf>,
    /// Para `Rename`: el renombrado ocurre en el lado izquierdo.
    pub(crate) rename_in_left: bool,
    pub(crate) size: u64,
}
pub(crate) static EMPTY_SYNC_STATS: SyncStats = SyncStats {
    copy_new: 0,
    update: 0,
    delete: 0,
    rename: 0,
    skip: 0,
    conflict: 0,
    bytes: 0,
};
/// Estadísticas del plan de sincronización.
#[derive(Default)]
pub(crate) struct SyncStats {
    pub(crate) copy_new: usize,
    pub(crate) update: usize,
    pub(crate) delete: usize,
    pub(crate) rename: usize,
    pub(crate) skip: usize,
    pub(crate) conflict: usize,
    pub(crate) bytes: u64,
}
/// Operaciones de gestión de archivos y carpetas dentro de un lado.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManageAct {
    NewDir,
    NewFile,
    Rename,
    Delete,
}
#[derive(Clone)]
pub(crate) struct ManagePrompt {
    pub(crate) left: bool,
    pub(crate) act: ManageAct,
    /// Para crear: carpeta contenedora. Para renombrar o borrar: el elemento.
    pub(crate) rel: PathBuf,
    /// Nombre actual (renombrar) o nuevo nombre (crear).
    pub(crate) name: String,
    pub(crate) is_dir: bool,
    pub(crate) error: Option<String>,
    pub(crate) focus: bool,
}
/// Elemento seleccionado para borrado por lotes.
#[derive(Clone)]
pub(crate) struct DeleteItem {
    pub(crate) rel: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) in_left: bool,
    pub(crate) in_right: bool,
}
/// Diálogo de borrado por lotes de la selección (uno o ambos lados).
pub(crate) struct DeletePrompt {
    pub(crate) items: Vec<DeleteItem>,
    pub(crate) left: bool,
    pub(crate) right: bool,
    pub(crate) error: Option<String>,
}
impl DeletePrompt {
    pub(crate) fn from_selection(
        entries: &[Entry],
        selected: &BTreeSet<usize>,
        can_l: bool,
        can_r: bool,
        side: Option<bool>,
    ) -> Option<Self> {
        let rows: Vec<(PathBuf, bool, bool, bool)> = selected
            .iter()
            .filter_map(|&i| entries.get(i))
            .map(|e| (e.rel.clone(), e.is_dir, e.left.is_some(), e.right.is_some()))
            .collect();
        Self::from_rows(rows, can_l, can_r, side)
    }

    /// Construye el borrado por lotes a partir de `(ruta, es_carpeta, está_izq, está_der)`.
    /// Si se elige una carpeta junto con elementos de su interior, solo se
    /// conserva la carpeta: borrarla ya elimina todo su contenido.
    pub(crate) fn from_rows(
        rows: Vec<(PathBuf, bool, bool, bool)>,
        can_l: bool,
        can_r: bool,
        side: Option<bool>,
    ) -> Option<Self> {
        let mut all: Vec<DeleteItem> = rows
            .into_iter()
            .map(|(rel, is_dir, in_left, in_right)| DeleteItem {
                rel,
                is_dir,
                in_left,
                in_right,
            })
            .collect();
        if all.is_empty() {
            return None;
        }
        // Si el borrado viene de un panel concreto, solo cuentan los elementos
        // que existen en ese panel.
        if let Some(s) = side {
            all.retain(|i| if s { i.in_left } else { i.in_right });
            if all.is_empty() {
                return None;
            }
        }
        // De menos a más profundo, conservando solo los elementos que no
        // estén contenidos en otra carpeta ya seleccionada.
        all.sort_by_key(|item| item.rel.components().count());
        let mut items: Vec<DeleteItem> = Vec::new();
        for it in all {
            if items.iter().any(|kept| it.rel.starts_with(&kept.rel)) {
                continue;
            }
            items.push(it);
        }
        // Profundidad descendente: se borran primero los hijos y luego el padre.
        items.reverse();
        let exists_l = items.iter().any(|i| i.in_left);
        let exists_r = items.iter().any(|i| i.in_right);
        Some(Self {
            items,
            left: can_l && exists_l && side != Some(false),
            right: can_r && exists_r && side != Some(true),
            error: None,
        })
    }
}
/// Diálogo de propiedades (información del archivo/carpeta).
pub(crate) struct PropertiesDialog {
    /// `true` = lado izquierdo, `false` = lado derecho.
    pub(crate) left: bool,
    /// Ruta relativa del elemento.
    pub(crate) rel: PathBuf,
    /// `true` si es carpeta.
    pub(crate) is_dir: bool,
    /// Metadatos del lado correspondiente (si existe en ese lado).
    pub(crate) meta: Option<Meta>,
    /// Ruta absoluta resuelta (para locales/git) o remota.
    pub(crate) abs_path: String,
    /// Para carpetas: (tamaño total recursivo, número de archivos) según el lado.
    pub(crate) dir_size: Option<(u64, usize)>,
}
impl PropertiesDialog {
    pub(crate) fn new(left: bool, e: &Entry, spec: &Option<Spec>, entries: &[Entry]) -> Self {
        let meta = if left { &e.left } else { &e.right };
        let abs = if let Some(spec) = spec {
            match spec {
                Spec::Local(root) => root.join(&e.rel).to_string_lossy().to_string(),
                Spec::Git { dir, .. } => format!("git:{}", dir.join(&e.rel).to_string_lossy()),
                Spec::Sftp(c) | Spec::Ftp(c) => {
                    format!(
                        "{}://{}@{}:{}/{}",
                        if matches!(spec, Spec::Sftp(_)) { "sftp" } else { "ftp" },
                        c.user,
                        c.host,
                        c.port,
                        e.rel.to_string_lossy()
                    )
                }
            }
        } else {
            String::new()
        };
        // Las carpetas no tienen un tamaño propio útil: se suma el de su
        // contenido usando los metadatos ya escaneados (sin E/S adicional).
        let dir_size = if e.is_dir && meta.is_some() {
            Some(folder_size(entries, &e.rel, left))
        } else {
            None
        };
        Self {
            left,
            rel: e.rel.clone(),
            is_dir: e.is_dir,
            meta: meta.clone(),
            abs_path: abs,
            dir_size,
        }
    }
}
/// Estado del diálogo de sincronización (dos pasos: dry-run y confirmación).
pub(crate) struct SyncPrompt {
    /// Paso actual: 0 = configuración/dry-run, 1 = revisar plan/confirmar.
    pub(crate) step: usize,
    /// Opciones elegidas por el usuario.
    pub(crate) options: SyncOptions,
    /// Plan calculado en el dry-run (solo en step 1).
    pub(crate) plan: Option<SyncPlan>,
    /// Mensaje de error si el dry-run falla.
    pub(crate) error: Option<String>,
    /// Indica si se está calculando el dry-run.
    pub(crate) loading: bool,
    /// Canal para recibir el resultado del dry-run en segundo plano.
    pub(crate) rx: Option<Receiver<Result<SyncPlan, String>>>,
    /// Mensaje del commit cuando el destino es una rama de git.
    pub(crate) commit_message: String,
}
impl SyncPrompt {
    pub(crate) fn new() -> Self {
        Self {
            step: 0,
            options: SyncOptions::default(),
            plan: None,
            error: None,
            loading: false,
            rx: None,
            commit_message: String::new(),
        }
    }
}
/// Explorador de carpetas de un sitio remoto (SFTP/FTP). Permite recorrer el
/// servidor y elegir la carpeta que se cargará en ese lado.
type RemoteBrowseReceiver = Receiver<Result<(String, Vec<(String, bool)>), String>>;

pub(crate) struct RemoteBrowser {
    pub(crate) left: bool,
    pub(crate) kind: SrcKind,
    pub(crate) host: String,
    pub(crate) port: String,
    pub(crate) user: String,
    pub(crate) password: String,
    pub(crate) auth: Auth,
    pub(crate) key_path: String,
    pub(crate) passphrase: String,
    /// FTPS: usar TLS explícito (solo para FTP).
    pub(crate) secure: bool,
    /// Carpeta que se está mostrando (lo que se escribirá en «Ruta remota»).
    pub(crate) path: String,
    /// Texto editable de la ruta (Enter o «Ir» para saltar).
    pub(crate) path_edit: String,
    pub(crate) rows: Vec<(String, bool)>,
    pub(crate) selected: Option<String>,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) rx: Option<RemoteBrowseReceiver>,
}
impl RemoteBrowser {
    pub(crate) fn conn_info(&self, path: &str) -> ConnInfo {
        let default_port = if self.kind == SrcKind::Sftp { 22 } else { 21 };
        ConnInfo {
            host: self.host.clone(),
            port: self.port.trim().parse().unwrap_or(default_port),
            user: self.user.clone(),
            password: self.password.clone(),
            auth: self.auth,
            key_path: self.key_path.clone(),
            passphrase: self.passphrase.clone(),
            remote_path: path.trim().to_string(),
            secure: self.secure,
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum OpKind {
    Copy,
    Save,
    Undo,
    Manage,
}
/// Resultado de una operación en segundo plano.
pub(crate) enum OpOutcome {
    Copy(CopyReport),
    /// Guardado hecho; `prev` es el contenido que tenía el archivo antes (None = no existía).
    Saved {
        prev: Option<Vec<u8>>,
        /// ID del commit (solo para guardados en git).
        commit_id: Option<String>,
        /// Rama HEAD activa (solo para detectar mismatches).
        head_branch: Option<String>,
        /// Rama de destino del guardado (solo para git).
        target_branch: Option<String>,
    },
    Restored,
    /// Crear, renombrar o borrar terminó; lleva el mensaje para la barra de estado.
    Managed(String),
}
/// Datos recalculados en segundo plano para un archivo recién guardado.
pub(crate) enum EntryUpdate {
    /// Fila de la comparación recalculada (o `None` si ya no existe o quedó
    /// oculta por las exclusiones de texto).
    Compared { rel: PathBuf, entry: Option<Entry> },
    /// Metadatos de la fila del listado de árbol de un lado.
    TreeRow { rel: PathBuf, meta: Option<Meta> },
}

/// Resultado de recalcular en segundo plano una sola fila de la comparación
/// de carpetas tras guardar un archivo.
pub(crate) struct EntryMsg {
    /// Lado guardado: `true` = izquierda, `false` = derecha.
    pub(crate) side: bool,
    /// Versión de `entries` con la que se calculó, para descartar resultados
    /// viejos si entretanto terminó un escaneo completo.
    pub(crate) version: u64,
    pub(crate) update: Result<EntryUpdate, String>,
}

/// Un guardado que se puede deshacer: contiene lo que había antes en el destino.
pub(crate) struct SaveRecord {
    pub(crate) file: FileRef,
    /// Lado donde se guardó (solo para mostrarlo).
    pub(crate) left: bool,
    pub(crate) prev: Option<Arc<Vec<u8>>>,
    pub(crate) when: String,
}
pub(crate) enum MenuAct {
    ToRight,
    ToLeft,
    Diff,
}
/// Rectángulos de widgets registrados durante las pruebas headless de egui.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct DbgRects {
    pub(crate) rows: Vec<Rect>,
    pub(crate) toolbar_delete: Option<Rect>,
    pub(crate) dialog_delete: Option<Rect>,
    pub(crate) context_delete: Option<Rect>,
    pub(crate) context_exclude: Option<Rect>,
    pub(crate) search_button: Option<Rect>,
    pub(crate) compare_button: Option<Rect>,
    /// Campos de ruta de la barra de comparación (izquierda/derecha).
    pub(crate) path_l: Option<Rect>,
    pub(crate) path_r: Option<Rect>,
    /// Flechas de desplazamiento de la tira de pestañas (si están visibles).
    pub(crate) tab_scroll_left: Option<Rect>,
    pub(crate) tab_scroll_right: Option<Rect>,
    /// Selector de tema claro/oscuro de la fila superior de controles.
    pub(crate) theme_toggle: Option<Rect>,
}
/// Lo que el usuario pidió en el panel de un lado.
#[derive(Default)]
pub(crate) struct SideEvent {
    /// Cargar el sitio guardado con ese número.
    pub(crate) site: Option<usize>,
    /// Abrir el diálogo de carpeta local ("Este equipo").
    pub(crate) local_folder: bool,
}
