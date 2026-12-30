//! Pestañas de comparación de archivos.
//!
//! La comparación de carpetas es siempre la pestaña base; cada archivo que se abre
//! para compararlo va en su propia pestaña. Cada lado de una pestaña puede apuntar a
//! cualquier archivo (local o remoto), no solo al que salió de la comparación de carpetas.

use crate::analysis::{Encoding, FileInfo};
use crate::diffview::{paint_diff_with_font, DiffAction, DiffView};
use crate::highlight;
use crate::icons::{icon_button, icon_only, Icon};
use crate::profiles::Profile;
use crate::remote::{self, Spec};
use crate::scan;
use crate::{
    fmt_time, human, warn_color, App, BranchMismatchPrompt, OpKind, OpOutcome, SavePrompt,
    SaveRecord, COPY_MAX,
};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, TextStyle, Ui,
    WidgetInfo, WidgetType,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

// ───────────────────────────── Tipos ─────────────────────────────

/// Un archivo dentro de un origen (carpeta local, servidor o rama de git).
#[derive(Clone)]
pub struct FileRef {
    pub spec: Spec,
    pub rel: PathBuf,
    /// `false` si el archivo todavía no existe en ese lado (se crearía al guardar).
    pub exists: bool,
}

impl FileRef {
    pub fn name(&self) -> String {
        self.rel
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.rel.display().to_string())
    }

    /// Identidad del archivo (para no abrir dos veces el mismo).
    pub fn key(&self) -> String {
        match &self.spec {
            Spec::Local(p) => p.join(&self.rel).display().to_string(),
            other => format!("{}/{}", other.describe().trim_end_matches('/'), self.rel.display()),
        }
    }

    /// Ruta absoluta en disco, solo si el origen es local.
    pub fn local_path(&self) -> Option<PathBuf> {
        match &self.spec {
            Spec::Local(p) => Some(p.join(&self.rel)),
            _ => None,
        }
    }
}

/// Firma de un archivo para detectar cambios hechos por otros programas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Firma actual de un archivo local (`None` si no existe o no se puede leer).
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    Some(FileStamp {
        size: md.len(),
        modified: md.modified().ok(),
    })
}

/// Archivo local elegido con el selector de archivos.
pub fn local_ref(p: &Path) -> FileRef {
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let name = p.file_name().map(PathBuf::from).unwrap_or_default();
    FileRef {
        spec: Spec::Local(dir),
        rel: name,
        exists: true,
    }
}

/// Interpreta la ruta escrita a mano en la cabecera de un panel y construye la
/// nueva referencia. En orígenes no locales admite la ruta completa mostrada
/// o una ruta relativa a la carpeta del origen (como «Ruta en el servidor…»).
pub(super) fn ref_from_path_text(cur: &FileRef, text: &str) -> Result<FileRef, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(crate::i18n::tr("Escribe la ruta del archivo").into());
    }
    match &cur.spec {
        Spec::Local(_) => {
            let p = Path::new(text);
            if p.file_name().is_none() {
                return Err(crate::i18n::tr("La ruta debe incluir un nombre de archivo").into());
            }
            let mut f = local_ref(p);
            f.exists = p.is_file();
            Ok(f)
        }
        other => {
            let base = other.describe();
            let base = base.trim_end_matches('/');
            let rel = match text
                .strip_prefix(base)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                Some(rest) => rest,
                None if other.is_remote() && text.contains("://") => {
                    return Err(
                        crate::i18n::tr("La ruta debe ser del mismo sitio remoto que el archivo actual").into(),
                    );
                }
                None => text.trim_start_matches('/'),
            };
            if rel.is_empty() {
                return Err(crate::i18n::tr("La ruta debe incluir un nombre de archivo").into());
            }
            Ok(FileRef {
                spec: cur.spec.clone(),
                rel: PathBuf::from(rel),
                exists: true,
            })
        }
    }
}

pub struct FileTab {
    pub id: u64,
    pub left: FileRef,
    pub right: FileRef,
    /// `None` mientras se cargan los archivos.
    pub diff: Option<DiffView>,
    pub rx: Option<Receiver<DiffView>>,
    /// Resaltado de sintaxis calculándose en segundo plano.
    pub hl_rx: Option<Receiver<HlResult>>,
    /// El resaltado ya se intentó (aunque el tipo no tenga sintaxis).
    pub hl_done: bool,
    /// Versión de contenido para la que se está calculando el resaltado.
    pub hl_version: u64,
    /// Firma del archivo al cargar/guardar, para detectar cambios externos.
    pub stamp_l: Option<FileStamp>,
    pub stamp_r: Option<FileStamp>,
    /// Se detectó un cambio externo en ese lado y aún no se resolvió.
    pub ext_l: bool,
    pub ext_r: bool,
}

impl FileTab {
    pub fn dirty(&self) -> bool {
        self.diff.as_ref().is_some_and(|d| d.dirty_l || d.dirty_r)
    }

    fn title(&self) -> String {
        let (a, b) = (self.left.name(), self.right.name());
        let t = if a == b { a } else { crate::trf!("{a} vs {b}", a = a, b = b) };
        elide(&t, 30)
    }

    /// Toma la firma actual de los archivos (al cargar, guardar o descartar un aviso).
    fn reset_stamps(&mut self) {
        self.reset_stamp(true);
        self.reset_stamp(false);
    }

    /// Actualiza la firma de un solo lado.
    fn reset_stamp(&mut self, left: bool) {
        if left {
            self.stamp_l = self.left.local_path().and_then(|p| file_stamp(&p));
            self.ext_l = false;
        } else {
            self.stamp_r = self.right.local_path().and_then(|p| file_stamp(&p));
            self.ext_r = false;
        }
    }
}

/// Archivo que cambió en disco mientras estaba abierto en una pestaña.
#[derive(Clone)]
pub struct ExtChange {
    pub tab_id: u64,
    pub left: bool,
    pub right: bool,
}

/// Acciones que esperan confirmación porque se perderían cambios sin guardar.
pub enum TabConfirm {
    Close(u64),
    Change { id: u64, left: bool, new: FileRef },
}

/// Vista principal a la que se quiere cambiar.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewTarget {
    Folders,
    Database,
}

/// Cambio de vista pendiente de confirmar porque hay pestañas con cambios sin guardar.
pub struct ViewSwitch {
    pub target: ViewTarget,
}

/// Ventana para escribir la ruta de un archivo del servidor.
pub struct PathPrompt {
    pub tab_id: u64,
    pub left: bool,
    pub text: String,
    /// Origen nuevo (p. ej. un sitio guardado); si es `None` se usa el actual del lado.
    pub spec: Option<Spec>,
}

/// Guardado en curso (para anotarlo en el historial cuando termine).
pub struct PendingSave {
    pub tab_id: u64,
    pub file: FileRef,
    pub left: bool,
    /// Recargar la pestaña al terminar (copia de archivo completo).
    pub reload: bool,
}

enum Payload {
    Bytes(Vec<u8>),
    /// Copiar tal cual el contenido de otro archivo.
    Copy(FileRef),
}

enum FileChange {
    Local(PathBuf),
    /// Ruta escrita a mano en la cabecera del panel.
    Path(String),
    Server,
    /// Cargar el archivo desde un sitio guardado (índice en `App::sites`).
    Site(usize),
}

enum MetaAct {
    Eol(bool, &'static str),
    Trail(bool, bool),
    /// Cambia la codificación con la que se guardará el lado indicado.
    Encoding(bool, Encoding),
    /// Iguala el estilo de saltos de línea del lado indicado al del otro.
    Match(bool),
}

fn elide(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let tail: String = s.chars().skip(n - (max - 1)).collect();
        format!("…{tail}", tail = tail)
    }
}

// ───────────────────────────── Carga ─────────────────────────────

struct Side {
    text: String,
    encoding: crate::analysis::Encoding,
    info: FileInfo,
}

fn load_side(f: &FileRef) -> Result<Option<Side>, String> {
    if !f.exists {
        return Ok(None);
    }
    let mut fs = remote::connect(&f.spec)?;
    let bytes = fs.read(&f.rel, scan::MAX_TEXT)?;
    let stat = fs.stat(&f.rel);
    let info = FileInfo::analyze(&bytes, stat);
    let (text, encoding) = scan::decode_encoded(bytes)?;
    // El resaltado de sintaxis NO se calcula al cargar: así el archivo aparece al instante.
    Ok(Some(Side {
        text,
        encoding,
        info,
    }))
}

fn load_diff(l: &FileRef, r: &FileRef) -> DiffView {
    // Carga los dos lados en paralelo (conexión, lectura y análisis independientes).
    let (a, b) = std::thread::scope(|s| {
        let ha = s.spawn(|| load_side(l));
        let hb = s.spawn(|| load_side(r));
        let a = ha
            .join()
            .unwrap_or_else(|_| Err(crate::i18n::tr("Falló la carga del archivo izquierdo").into()));
        let b = hb
            .join()
            .unwrap_or_else(|_| Err(crate::i18n::tr("Falló la carga del archivo derecho").into()));
        (a, b)
    });
    match (a, b) {
        (Ok(a), Ok(b)) => {
            let ta = a.as_ref().map_or("", |s| s.text.as_str());
            let tb = b.as_ref().map_or("", |s| s.text.as_str());
            // Todo texto decodificado (UTF-8, Latin-1, Windows-1252 o UTF-16)
            // se puede editar: al guardar se vuelve a codificar igual que se leyó.
            let mut d = DiffView::from_texts(ta, tb, a.is_some(), b.is_some(), true);
            d.info_l = a.as_ref().map(|s| s.info.clone());
            d.info_r = b.as_ref().map(|s| s.info.clone());
            d.set_file_encodings(
                a.as_ref().map(|s| s.encoding),
                b.as_ref().map(|s| s.encoding),
            );
            d
        }
        (Err(m), _) | (_, Err(m)) => DiffView::with_note(m),
    }
}

fn spawn_load(l: &FileRef, r: &FileRef, ctx: &egui::Context) -> Receiver<DiffView> {
    let (tx, rx) = channel();
    let (l, r, ctx) = (l.clone(), r.clone(), ctx.clone());
    std::thread::spawn(move || {
        let dv = load_diff(&l, &r);
        let _ = tx.send(dv);
        ctx.request_repaint();
    });
    rx
}

type HlResult = (
    Option<highlight::Highlighted>,
    Option<highlight::Highlighted>,
);

/// Calcula el resaltado de sintaxis de los dos archivos en segundo plano.
/// Así activarlo no bloquea la interfaz.
fn spawn_highlight(
    ltext: String,
    lname: String,
    rtext: String,
    rname: String,
    ctx: &egui::Context,
) -> Receiver<HlResult> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        // Los dos archivos se resaltan a la vez.
        let (l, r) = std::thread::scope(|s| {
            let hl = s.spawn(|| highlight::highlight(&ltext, &lname));
            let hr = s.spawn(|| highlight::highlight(&rtext, &rname));
            (hl.join().unwrap_or(None), hr.join().unwrap_or(None))
        });
        let _ = tx.send((l, r));
        ctx.request_repaint();
    });
    rx
}

mod impl_bar;
mod impl_file;
mod impl_save;
mod impl_switch;
mod impl_tabs;
mod render;
#[cfg(test)]
mod tests;
