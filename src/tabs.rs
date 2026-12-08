//! Pestañas de comparación de archivos.
//!
//! La comparación de carpetas es siempre la pestaña base; cada archivo que se abre
//! para compararlo va en su propia pestaña. Cada lado de una pestaña puede apuntar a
//! cualquier archivo (local o remoto), no solo al que salió de la comparación de carpetas.

use crate::analysis::FileInfo;
use crate::diffview::{paint_diff_with_font, DiffAction, DiffView};
use crate::highlight;
use crate::icons::{icon_button, icon_only, Icon};
use crate::profiles::Profile;
use crate::remote::{self, Spec};
use crate::scan;
use crate::{fmt_time, human, warn_color, App, OpKind, OpOutcome, SaveRecord, COPY_MAX};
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
            other => format!(
                "{}/{}",
                other.describe().trim_end_matches('/'),
                self.rel.display()
            ),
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
        let t = if a == b { a } else { format!("{a} vs {b}") };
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
    Server,
    /// Cargar el archivo desde un sitio guardado (índice en `App::sites`).
    Site(usize),
}

enum MetaAct {
    Eol(bool, &'static str),
    Trail(bool, bool),
    /// Iguala el estilo de saltos de línea del lado indicado al del otro.
    Match(bool),
}

fn elide(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let tail: String = s.chars().skip(n - (max - 1)).collect();
        format!("…{tail}")
    }
}

// ───────────────────────────── Carga ─────────────────────────────

struct Side {
    text: String,
    utf8: bool,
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
    let (text, utf8) = scan::decode(bytes)?;
    // El resaltado de sintaxis NO se calcula al cargar: así el archivo aparece al instante.
    Ok(Some(Side { text, utf8, info }))
}

fn load_diff(l: &FileRef, r: &FileRef) -> DiffView {
    // Carga los dos lados en paralelo (conexión, lectura y análisis independientes).
    let (a, b) = std::thread::scope(|s| {
        let ha = s.spawn(|| load_side(l));
        let hb = s.spawn(|| load_side(r));
        let a = ha
            .join()
            .unwrap_or_else(|_| Err("Falló la carga del archivo izquierdo".into()));
        let b = hb
            .join()
            .unwrap_or_else(|_| Err("Falló la carga del archivo derecho".into()));
        (a, b)
    });
    match (a, b) {
        (Ok(a), Ok(b)) => {
            let ta = a.as_ref().map_or("", |s| s.text.as_str());
            let tb = b.as_ref().map_or("", |s| s.text.as_str());
            let editable =
                a.as_ref().map_or(true, |s| s.utf8) && b.as_ref().map_or(true, |s| s.utf8);
            let mut d = DiffView::from_texts(ta, tb, a.is_some(), b.is_some(), editable);
            d.info_l = a.as_ref().map(|s| s.info.clone());
            d.info_r = b.as_ref().map(|s| s.info.clone());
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

// ───────────────────────────── Gestión de pestañas ─────────────────────────────

impl App {
    pub fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Construye el origen de un sitio guardado, recuperando la contraseña del llavero
    /// si el sitio la recuerda. Reutiliza la misma lógica que el formulario de carpetas.
    fn spec_from_site(site: &Profile) -> Result<Spec, String> {
        let mut cfg = crate::SourceCfg::new();
        let mut p = site.clone();
        p.name = format!("sitio:{}", site.name);
        if let Some(note) = cfg.apply_profile(&p) {
            return Err(note);
        }
        if cfg.secret().is_some_and(|s| s.is_empty()) {
            return Err(format!(
                "El sitio «{}» necesita contraseña: cárgalo primero en la pestaña Carpetas",
                site.name
            ));
        }
        cfg.to_spec()
    }

    /// Abre (o activa, si ya estaba abierta) la comparación de dos archivos.
    pub fn open_tab(&mut self, left: FileRef, right: FileRef, ctx: &egui::Context) {
        let (kl, kr) = (left.key(), right.key());
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.left.key() == kl && t.right.key() == kr)
        {
            self.active = i + 1;
            return;
        }
        self.next_tab_id += 1;
        let rx = spawn_load(&left, &right, ctx);
        self.tabs.push(FileTab {
            id: self.next_tab_id,
            left,
            right,
            diff: None,
            rx: Some(rx),
            hl_rx: None,
            hl_done: false,
            hl_version: 0,
            stamp_l: None,
            stamp_r: None,
            ext_l: false,
            ext_r: false,
        });
        self.active = self.tabs.len();
    }

    /// Abre en una pestaña el archivo de una fila de la comparación de carpetas.
    pub fn open_entry_tab(&mut self, i: usize, ctx: &egui::Context) {
        let (Some(sl), Some(sr)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let Some(e) = self.entries.get(i) else {
            return;
        };
        let left = FileRef {
            spec: sl,
            rel: e.rel.clone(),
            exists: e.left.is_some(),
        };
        let right = FileRef {
            spec: sr,
            rel: e.rel.clone(),
            exists: e.right.is_some(),
        };
        self.open_tab(left, right, ctx);
    }

    pub fn reload_tab(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        let (l, r) = (self.tabs[i].left.clone(), self.tabs[i].right.clone());
        self.tabs[i].diff = None;
        self.tabs[i].hl_rx = None;
        self.tabs[i].hl_done = false;
        self.tabs[i].rx = Some(spawn_load(&l, &r, ctx));
    }

    /// Recarga las pestañas (sin cambios pendientes) que muestran este archivo.
    pub fn reload_matching(&mut self, file: &FileRef, except: Option<u64>, ctx: &egui::Context) {
        let k = file.key();
        let ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| {
                Some(t.id) != except && !t.dirty() && (t.left.key() == k || t.right.key() == k)
            })
            .map(|t| t.id)
            .collect();
        for id in ids {
            self.reload_tab(id, ctx);
        }
    }

    /// Recibe los archivos que terminaron de cargarse y el resaltado en segundo plano.
    pub fn poll_tabs(&mut self, ctx: &egui::Context) {
        let (all, context, hl) = (self.diff_show_all, self.diff_context, self.diff_highlight);
        let wrap = self.diff_wrap;
        let mut repaint = false;
        for t in self.tabs.iter_mut() {
            match t.rx.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(mut dv)) => {
                    dv.set_view(all, context);
                    dv.highlight = hl;
                    dv.wrap = wrap;
                    t.diff = Some(dv);
                    t.rx = None;
                    t.hl_done = false;
                    t.hl_rx = None;
                    t.reset_stamps();
                }
                Some(Err(TryRecvError::Disconnected)) => {
                    t.diff = Some(DiffView::with_note("No se pudo cargar el archivo".into()));
                    t.rx = None;
                    t.hl_done = true;
                    t.reset_stamps();
                }
                _ => {}
            }
            if let Some(rx) = t.hl_rx.as_ref() {
                match rx.try_recv() {
                    Ok((l, r)) => {
                        if let Some(d) = t.diff.as_mut() {
                            d.set_highlight(l, r);
                        }
                        let stale = t
                            .diff
                            .as_ref()
                            .is_some_and(|d| d.edit_version != t.hl_version);
                        t.hl_rx = None;
                        t.hl_done = !stale;
                        repaint = true;
                    }
                    Err(TryRecvError::Disconnected) => {
                        t.hl_rx = None;
                        t.hl_done = true;
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        if repaint {
            self.ctx_repaint(ctx);
        }
    }

    /// Pide repintar (el resaltado llegó tarde).
    fn ctx_repaint(&self, ctx: &egui::Context) {
        ctx.request_repaint();
    }

    /// Recarga un solo lado porque cambió en disco. Las ediciones del otro lado se conservan.
    pub fn reload_side(&mut self, id: u64, left: bool, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        let mut f = if left {
            self.tabs[i].left.clone()
        } else {
            self.tabs[i].right.clone()
        };
        if let Some(p) = f.local_path() {
            f.exists = std::fs::metadata(&p).map(|m| m.is_file()).unwrap_or(false);
        }
        match load_side(&f) {
            Ok(side) => {
                let stamp = f.local_path().and_then(|p| file_stamp(&p));
                if let Some(d) = self.tabs[i].diff.as_mut() {
                    match &side {
                        Some(s) => d.reload_side(left, &s.text, true, Some(s.info.clone()), s.utf8),
                        None => d.reload_side(left, "", false, None, true),
                    }
                }
                if left {
                    self.tabs[i].left.exists = f.exists;
                    self.tabs[i].stamp_l = stamp;
                    self.tabs[i].ext_l = false;
                } else {
                    self.tabs[i].right.exists = f.exists;
                    self.tabs[i].stamp_r = stamp;
                    self.tabs[i].ext_r = false;
                }
                self.tabs[i].hl_done = false;
                self.tabs[i].hl_rx = None;
                self.msg = "Archivo recargado desde el disco".into();
            }
            Err(m) => {
                // Si no se puede leer (binario, permisos…), se acepta la firma actual
                // para no preguntar en bucle; el mensaje explica lo que pasó.
                let stamp = f.local_path().and_then(|p| file_stamp(&p));
                if left {
                    self.tabs[i].stamp_l = stamp;
                    self.tabs[i].ext_l = false;
                } else {
                    self.tabs[i].stamp_r = stamp;
                    self.tabs[i].ext_r = false;
                }
                self.msg = format!("No se pudo recargar el archivo: {m}");
            }
        }
        ctx.request_repaint();
    }

    /// Vigila los archivos locales abiertos y avisa si otro programa los modificó.
    /// Solo se pregunta por la pestaña que tiene el foco.
    pub fn poll_external_changes(&mut self, ctx: &egui::Context) {
        let has_local = self.tabs.iter().any(|t| {
            t.diff.as_ref().is_some_and(|d| d.note.is_none())
                && (t.left.local_path().is_some() || t.right.local_path().is_some())
        });
        if !has_local {
            return;
        }
        // Mientras guardamos nosotros mismos, el archivo cambia por una razón conocida.
        if self.copying || self.pending_save.is_some() {
            return;
        }
        // Sin interacción también hay que repintar para poder revisar el disco.
        ctx.request_repaint_after(Duration::from_secs(1));
        let now = Instant::now();
        if let Some(prev) = self.last_watch {
            if now.duration_since(prev) < Duration::from_secs(1) {
                return;
            }
        }
        self.last_watch = Some(now);

        // El aviso pertenece a una pestaña: si el usuario cambia de pestaña, se oculta.
        if let Some(c) = &self.ext_prompt {
            let active_id = self
                .active
                .checked_sub(1)
                .and_then(|i| self.tabs.get(i))
                .map(|t| t.id);
            if active_id != Some(c.tab_id) {
                self.ext_prompt = None;
            }
        }

        let mut found: Option<ExtChange> = None;
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if t.diff.is_none() || t.rx.is_some() {
                continue;
            }
            // Binarios, archivos demasiado grandes o errores: no hay texto que recargar.
            if t.diff.as_ref().is_some_and(|d| d.note.is_some()) {
                continue;
            }
            if let Some(p) = t.left.local_path() {
                if file_stamp(&p) != t.stamp_l {
                    t.ext_l = true;
                }
            }
            if let Some(p) = t.right.local_path() {
                if file_stamp(&p) != t.stamp_r {
                    t.ext_r = true;
                }
            }
            if (t.ext_l || t.ext_r)
                && self.ext_prompt.is_none()
                && self.active == i + 1
                && found.is_none()
            {
                found = Some(ExtChange {
                    tab_id: t.id,
                    left: t.ext_l,
                    right: t.ext_r,
                });
            }
        }
        if let Some(c) = found {
            self.ext_prompt = Some(c);
        }
    }

    /// El usuario decidió no recargar: se acepta el estado actual del disco como referencia.
    pub fn dismiss_external_change(&mut self, tab_id: u64) {
        if let Some(i) = self.tab_index(tab_id) {
            self.tabs[i].reset_stamps();
        }
        self.ext_prompt = None;
    }

    /// Recarga los lados indicados y cierra el aviso.
    pub fn accept_external_change(&mut self, ctx: &egui::Context) {
        let Some(c) = self.ext_prompt.take() else {
            return;
        };
        if c.left {
            self.reload_side(c.tab_id, true, ctx);
        }
        if c.right {
            self.reload_side(c.tab_id, false, ctx);
        }
    }

    pub fn request_close(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        if self.tabs[i].dirty() {
            self.tab_confirm = Some(TabConfirm::Close(id));
        } else {
            self.close_tab(id, ctx);
        }
    }

    pub fn close_tab(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        let idx = i + 1;
        self.tabs.remove(i);
        if self.active == idx {
            self.active = idx - 1;
        } else if self.active > idx {
            self.active -= 1;
        }
        if self.active == 0 && self.stale {
            self.stale = false;
            self.refresh(ctx);
        }
    }

    /// Cambia el archivo de un lado de la pestaña por otro cualquiera.
    pub fn change_file(&mut self, id: u64, left: bool, new: FileRef, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        if self.tabs[i].diff.as_ref().is_some_and(|d| d.dirty(left)) {
            self.tab_confirm = Some(TabConfirm::Change { id, left, new });
            return;
        }
        self.apply_change(id, left, new, ctx);
    }

    fn apply_change(&mut self, id: u64, left: bool, new: FileRef, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        if left {
            self.tabs[i].left = new;
        } else {
            self.tabs[i].right = new;
        }
        self.reload_tab(id, ctx);
    }

    // ───────────── Barra de pestañas ─────────────

    pub fn tab_bar(&mut self, ui: &mut Ui) {
        let mut activate: Option<usize> = None;
        let mut close: Option<u64> = None;
        let mut leave_db = false;
        ui.horizontal(|ui| {
            let view_label = if self.db_compare_open {
                "Comparación: Base de datos"
            } else if self.active == 0 {
                "Comparación: Carpetas"
            } else {
                "Comparación: Archivos"
            };
            ui.label(RichText::new(view_label).strong());
            for (i, t) in self.tabs.iter().enumerate() {
                let idx = i + 1;
                ui.separator();
                let title_text = format!("{}{}", t.title(), if t.dirty() { " *" } else { "" });
                let tip = format!("{}\n{}", t.left.key(), t.right.key());

                // Tamaños fijos para el botón
                let btn_size = 18.0;
                let btn_margin = 4.0;
                let btn_gap = 4.0;
                let title_pad = 8.0;

                // Medir el ancho del texto del título
                let font_id = TextStyle::Button.resolve(ui.style());
                let galley =
                    ui.fonts(|f| f.layout_no_wrap(title_text.clone(), font_id, Color32::WHITE));
                let title_w = galley.size().x;

                // Ancho total de la pestaña: solo el título + botón de cerrar.
                let tab_w = title_pad + title_w + title_pad + btn_gap + btn_size + btn_margin;
                // Alto: el del texto con un pequeño margen, respetando el mínimo de interacción.
                let tab_h = (galley.size().y + 8.0).max(ui.spacing().interact_size.y);

                // Reservar exactamente ese ancho y alto: la pestaña no ocupa el resto de la barra.
                let (tab_rect, tab_resp) =
                    ui.allocate_exact_size(vec2(tab_w, tab_h), Sense::click());
                tab_resp.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        self.active == idx && !self.db_compare_open,
                        title_text.clone(),
                    )
                });

                // Detectar clic en la pestaña
                let tab_clicked = tab_resp.clicked();
                let tab_middle = tab_resp.middle_clicked();

                // Calcular rects internos
                let cy = tab_rect.center().y;
                let btn_x = tab_rect.right() - btn_margin - btn_size;
                let btn_y = cy - btn_size / 2.0;
                let btn_rect = Rect::from_min_size(pos2(btn_x, btn_y), vec2(btn_size, btn_size));
                let title_rect =
                    Rect::from_min_max(tab_rect.min, pos2(btn_x - btn_gap, tab_rect.max.y));

                // Detectar hover/click en botón
                let mouse_pos = tab_resp.hover_pos();
                let btn_hovered = mouse_pos.map(|p| btn_rect.contains(p)).unwrap_or(false);
                let btn_clicked = tab_clicked && btn_hovered;
                let title_clicked = tab_clicked && !btn_hovered;

                // Mostrar puntero (mano) en lugar del cursor de texto al pasar por la pestaña.
                if tab_resp.hovered() || btn_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                if title_clicked {
                    leave_db = true;
                    activate = Some(idx);
                }
                if tab_middle {
                    close = Some(t.id);
                }
                if btn_clicked {
                    close = Some(t.id);
                }

                // Dibujar fondo de la pestaña (seleccionada / hover)
                let p = ui.painter();
                let selected = self.active == idx && !self.db_compare_open;
                let visuals = ui.style().interact_selectable(&tab_resp, selected);
                let bg_rect = tab_rect.expand(visuals.expansion);
                if selected || tab_resp.hovered() || tab_resp.highlighted() || tab_resp.has_focus()
                {
                    p.rect(
                        bg_rect,
                        visuals.rounding,
                        visuals.weak_bg_fill,
                        visuals.bg_stroke,
                    );
                }

                // Dibujar título
                let text_pos = ui
                    .layout()
                    .align_size_within_rect(galley.size(), title_rect.shrink2(vec2(8.0, 4.0)))
                    .min;
                p.galley(text_pos, galley, visuals.text_color());

                // Dibujar botón de cerrar
                let (bg_color, fg_color) = if btn_clicked {
                    (Color32::from_rgb(180, 40, 40), Color32::WHITE)
                } else if btn_hovered {
                    (Color32::from_rgb(220, 60, 60), Color32::WHITE)
                } else {
                    (
                        Color32::from_rgba_unmultiplied(120, 120, 120, 60),
                        Color32::from_rgb(180, 80, 80),
                    )
                };
                p.rect_filled(btn_rect, 4.0, bg_color);
                p.text(
                    btn_rect.center(),
                    Align2::CENTER_CENTER,
                    "×",
                    FontId::proportional(14.0),
                    fg_color,
                );

                // Tooltip
                if btn_hovered {
                    tab_resp.clone().on_hover_text("Cerrar pestaña");
                } else if tab_resp.hovered() {
                    tab_resp.clone().on_hover_text(tip);
                }
            }
        });
        let ctx = ui.ctx().clone();
        if leave_db {
            self.db_compare_open = false;
            self.db_ui.leave();
            self.msg = "Listo".to_string();
        }
        if let Some(a) = activate {
            self.active = a;
            if a == 0 && self.stale {
                self.stale = false;
                self.refresh(&ctx);
            }
        }
        if let Some(id) = close {
            self.request_close(id, &ctx);
        }
    }

    // ───────────── Ventanas de confirmación ─────────────

    pub fn tab_windows(&mut self, ctx: &egui::Context) {
        // Ventana de atajos de teclado
        if self.show_shortcuts {
            let mut close = false;
            egui::Window::new("Atajos de teclado")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(460.0);
                    ui.label(RichText::new("Comparación de archivos").strong());
                    ui.add_space(4.0);
                    egui::Grid::new("atajos_archivos").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                        for (keys, what) in [
                            ("Ctrl+Z", "Deshacer la última edición o fusión"),
                            ("Ctrl+Y / Ctrl+Mayús+Z", "Rehacer"),
                            ("Ctrl+C / Ctrl+X / Ctrl+V", "Copiar, cortar y pegar texto"),
                            ("Ctrl+A", "Seleccionar todo el texto del panel con el foco"),
                            ("Intro / Retroceso", "Editar el texto como en un editor"),
                            ("F4 / Alt+↓", "Siguiente diferencia"),
                            ("Mayús+F4 / Alt+↑", "Diferencia anterior"),
                            ("Ctrl+F", "Buscar texto"),
                            ("F3 / Mayús+F3", "Siguiente / anterior coincidencia"),
                            ("Ctrl+G", "Ir a una línea"),
                            ("Ctrl+S", "Guardar cambios (lado izquierdo; si no, el derecho)"),
                            ("Flechas / Inicio / Fin", "Mover el cursor de texto"),
                            ("Ctrl+Inicio / Ctrl+Fin", "Ir al principio / final del archivo"),
                            ("Ctrl+Flechas", "Mover el cursor por palabras o párrafos"),
                            ("Mayús+Flechas", "Seleccionar texto"),
                            ("RePág / AvPág", "Desplazar el texto una página"),
                            ("Doble clic", "Seleccionar la palabra bajo el cursor"),
                            ("Escape", "Contraer la selección de texto"),
                            ("Enter", "Aceptar en los diálogos"),
                        ] {
                            ui.label(RichText::new(keys).monospace());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new("Comparación de carpetas").strong());
                    ui.add_space(4.0);
                    egui::Grid::new("atajos_carpetas").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                        for (keys, what) in [
                            ("F5", "Refrescar la comparación"),
                            ("Ctrl+A", "Seleccionar todas las filas visibles"),
                            ("Supr", "Borrar la selección"),
                            ("Ctrl+D", "Seleccionar diferencias de ambos lados"),
                            ("Ctrl+Mayús+D", "Diferencias del lado izquierdo: oculta lo que solo existe a la derecha"),
                            ("Ctrl+Alt+D", "Diferencias del lado derecho: oculta lo que solo existe a la izquierda"),
                            ("Ctrl+Mayús+S", "Sincronización: simular y aplicar cambios"),
                            ("Ctrl+F", "Buscar carpetas o archivos en ambos paneles"),
                            ("Clic / Ctrl+clic / Mayús+clic", "Seleccionar / añadir / seleccionar un rango"),
                            ("Doble clic", "Abrir un archivo en su propia pestaña"),
                            ("Clic derecho", "Menú de acciones del lado pulsado"),
                            ("Enter", "Aceptar en los diálogos"),
                            ("Escape", "Cerrar los diálogos"),
                        ] {
                            ui.label(RichText::new(keys).monospace());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    if ui.button("Cerrar").clicked() {
                        close = true;
                    }
                });
            if close {
                self.show_shortcuts = false;
            }
        }

        // Acerca del programa
        if self.show_about {
            let mut close = false;
            egui::Window::new("Acerca de Mirror Mirror")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(420.0);
                    ui.heading("Mirror Mirror");
                    ui.label(RichText::new(format!("Versión {}", env!("CARGO_PKG_VERSION"))).weak());
                    ui.add_space(6.0);
                    ui.label("Comparador de carpetas, archivos y servidores remotos (SFTP/FTP), con soporte para ramas de git, sesiones guardadas y edición con fusión de diferencias.");
                    ui.add_space(4.0);
                    ui.label(RichText::new("Licencia MIT.").weak());
                    ui.add_space(8.0);
                    if ui.button("Cerrar").clicked() {
                        close = true;
                    }
                });
            if close {
                self.show_about = false;
            }
        }

        // Cambios sin guardar
        if let Some(c) = &self.tab_confirm {
            let msg = match c {
                TabConfirm::Close(_) => {
                    "Hay cambios sin guardar en esta pestaña. Si la cierras se perderán."
                }
                TabConfirm::Change { .. } => {
                    "Hay cambios sin guardar en este lado. Si cambias de archivo se perderán."
                }
            };
            let mut decision: Option<bool> = None;
            egui::Window::new("Cambios sin guardar")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(msg);
                    ui.horizontal(|ui| {
                        if ui.button("Descartar y continuar").clicked() {
                            decision = Some(true);
                        }
                        if ui.button("Cancelar").clicked() {
                            decision = Some(false);
                        }
                    });
                });
            match decision {
                Some(true) => {
                    if let Some(c) = self.tab_confirm.take() {
                        match c {
                            TabConfirm::Close(id) => self.close_tab(id, ctx),
                            TabConfirm::Change { id, left, new } => {
                                self.apply_change(id, left, new, ctx)
                            }
                        }
                    }
                }
                Some(false) => self.tab_confirm = None,
                None => {}
            }
        }

        // Ruta de un archivo del servidor
        if let Some(p) = self.path_prompt.as_mut() {
            let (mut ok, mut cancel) = (false, false);
            egui::Window::new("Archivo del servidor")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(440.0);
                    ui.label("Ruta del archivo, relativa a la carpeta remota de la conexión:");
                    let resp = ui.add(egui::TextEdit::singleline(&mut p.text).desired_width(400.0));
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        ok = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Abrir").clicked() {
                            ok = true;
                        }
                        if ui.button("Cancelar").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel {
                self.path_prompt = None;
            } else if ok {
                if let Some(p) = self.path_prompt.take() {
                    let rel = p.text.trim().trim_start_matches('/').to_string();
                    if rel.is_empty() {
                        self.msg = "Escribe la ruta del archivo".into();
                    } else if let Some(i) = self.tab_index(p.tab_id) {
                        let t = &self.tabs[i];
                        let spec = p.spec.unwrap_or_else(|| {
                            if p.left {
                                t.left.spec.clone()
                            } else {
                                t.right.spec.clone()
                            }
                        });
                        let new = FileRef {
                            spec,
                            rel: PathBuf::from(rel),
                            exists: true,
                        };
                        self.change_file(p.tab_id, p.left, new, ctx);
                    }
                }
            }
        }

        // Un archivo abierto cambió en el disco por otro programa.
        if let Some(c) = self.ext_prompt.clone() {
            if let Some(i) = self.tab_index(c.tab_id) {
                let (name_l, name_r) = {
                    let t = &self.tabs[i];
                    (t.left.name(), t.right.name())
                };
                let mut parts = Vec::new();
                if c.left {
                    parts.push(format!("«{name_l}» (izquierdo)"));
                }
                if c.right {
                    parts.push(format!("«{name_r}» (derecho)"));
                }
                let (subject, verb) = if parts.len() == 1 {
                    (format!("El archivo {}", parts[0]), "cambió")
                } else {
                    (format!("Los archivos {}", parts.join(" y ")), "cambiaron")
                };
                let message = format!(
                    "{subject} {verb} en el disco mientras estaba abierto en esta pestaña."
                );
                let (dirty_l, dirty_r) = self.tabs[i]
                    .diff
                    .as_ref()
                    .map(|d| (d.dirty_l, d.dirty_r))
                    .unwrap_or((false, false));
                let loses = (c.left && dirty_l) || (c.right && dirty_r);
                let mut decision: Option<bool> = None;
                egui::Window::new("Archivo modificado por otro programa")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.set_max_width(480.0);
                        ui.label(message);
                        if loses {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Al recargar se perderán los cambios sin guardar de ese lado.",
                                )
                                .color(warn_color(ui.visuals().dark_mode)),
                            );
                        }
                        ui.add_space(6.0);
                        ui.label("¿Quieres volver a leerlo desde el disco?");
                        ui.horizontal(|ui| {
                            if ui.button("Recargar").clicked() {
                                decision = Some(true);
                            }
                            if ui.button("No recargar").clicked() {
                                decision = Some(false);
                            }
                        });
                    });
                match decision {
                    Some(true) => self.accept_external_change(ctx),
                    Some(false) => self.dismiss_external_change(c.tab_id),
                    None => {}
                }
            } else {
                self.ext_prompt = None;
            }
        }
    }

    // ───────────── Guardar, copiar y deshacer ─────────────

    /// Escribe un archivo. Antes de sobrescribir lee y conserva lo que había, para poder
    /// deshacer el guardado.
    #[allow(clippy::too_many_arguments)]
    fn begin_write(
        &mut self,
        file: FileRef,
        existed: bool,
        payload: Payload,
        kind: OpKind,
        tab_id: u64,
        left: bool,
        reload: bool,
        ctx: &egui::Context,
    ) {
        if self.busy() {
            return;
        }
        self.pending_save = Some(PendingSave {
            tab_id,
            file: file.clone(),
            left,
            reload,
        });
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = kind;
        self.copying = true;
        self.total = 1;
        self.progress.store(0, Ordering::Relaxed);
        self.msg = "Guardando…".into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let bytes = match payload {
                    Payload::Bytes(b) => b,
                    Payload::Copy(src) => {
                        let mut s = remote::connect(&src.spec)?;
                        s.read(&src.rel, COPY_MAX)?
                    }
                };
                let mut fs = remote::connect(&file.spec)?;
                let prev = if existed {
                    Some(fs.read(&file.rel, COPY_MAX).map_err(|e| {
                        format!("No se pudo respaldar el archivo antes de guardar (no se guardó nada): {e}")
                    })?)
                } else {
                    None
                };
                if let Some(parent) = file.rel.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs.mkdir_all(parent)?;
                    }
                }
                fs.write(&file.rel, &bytes, None)?;
                Ok(OpOutcome::Saved { prev })
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    /// Guarda el contenido fusionado de un lado de la pestaña.
    pub fn start_save(&mut self, tab_id: u64, left: bool, ctx: &egui::Context) {
        let Some(i) = self.tab_index(tab_id) else {
            return;
        };
        let t = &self.tabs[i];
        let Some(d) = &t.diff else {
            return;
        };
        let bytes = d.bytes(left);
        let existed = if left { d.exists_l } else { d.exists_r };
        let file = if left {
            t.left.clone()
        } else {
            t.right.clone()
        };
        self.begin_write(
            file,
            existed,
            Payload::Bytes(bytes),
            OpKind::Save,
            tab_id,
            left,
            false,
            ctx,
        );
    }

    /// Reemplaza el archivo de un lado por el del otro, tal cual.
    pub fn copy_whole(&mut self, tab_id: u64, from_left: bool, ctx: &egui::Context) {
        let Some(i) = self.tab_index(tab_id) else {
            return;
        };
        let t = &self.tabs[i];
        let Some(d) = &t.diff else {
            return;
        };
        let (src, dst, existed) = if from_left {
            (t.left.clone(), t.right.clone(), d.exists_r)
        } else {
            (t.right.clone(), t.left.clone(), d.exists_l)
        };
        let dst_left = !from_left;
        self.begin_write(
            dst,
            existed,
            Payload::Copy(src),
            OpKind::Save,
            tab_id,
            dst_left,
            true,
            ctx,
        );
    }

    /// Restaura un archivo al contenido que tenía antes de un guardado.
    pub fn undo_save(&mut self, idx: usize, ctx: &egui::Context) {
        if self.busy() || idx >= self.journal.len() {
            return;
        }
        let rec = &self.journal[idx];
        let (file, prev) = (rec.file.clone(), rec.prev.clone());
        self.pending_undo = Some(idx);
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Undo;
        self.copying = true;
        self.total = 1;
        self.progress.store(0, Ordering::Relaxed);
        self.msg = "Restaurando…".into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut fs = remote::connect(&file.spec)?;
                match &prev {
                    Some(bytes) => {
                        if let Some(parent) = file.rel.parent() {
                            if !parent.as_os_str().is_empty() {
                                fs.mkdir_all(parent)?;
                            }
                        }
                        fs.write(&file.rel, bytes, None)?;
                    }
                    // El archivo no existía antes de guardar: se vuelve a borrar.
                    None => fs.remove_file(&file.rel)?,
                }
                Ok(OpOutcome::Restored)
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    /// Un guardado terminó bien: se anota para poder deshacerlo.
    pub fn on_saved(&mut self, prev: Option<Vec<u8>>, ctx: &egui::Context) {
        let Some(ps) = self.pending_save.take() else {
            return;
        };
        self.journal.push(SaveRecord {
            file: ps.file.clone(),
            left: ps.left,
            prev: prev.map(Arc::new),
            when: chrono::Local::now().format("%H:%M:%S").to_string(),
        });
        self.trim_journal();
        if let Some(i) = self.tab_index(ps.tab_id) {
            if ps.left {
                self.tabs[i].left.exists = true;
            } else {
                self.tabs[i].right.exists = true;
            }
            if !ps.reload {
                if let Some(d) = self.tabs[i].diff.as_mut() {
                    d.mark_saved(ps.left);
                }
            }
            // El archivo en disco acaba de cambiar por nosotros: esa es la nueva referencia.
            self.tabs[i].reset_stamp(ps.left);
        }
        if ps.reload {
            self.reload_tab(ps.tab_id, ctx);
        }
        self.reload_matching(&ps.file, Some(ps.tab_id), ctx);
        self.stale = true;
        self.msg = "Archivo guardado. Puedes revertirlo con «Deshacer guardado».".into();
    }

    /// Un guardado se deshizo: se recargan las pestañas afectadas.
    pub fn on_restored(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.pending_undo.take() {
            if i < self.journal.len() {
                let rec = self.journal.remove(i);
                let k = rec.file.key();
                let exists = rec.prev.is_some();
                for t in self.tabs.iter_mut() {
                    if t.left.key() == k {
                        t.left.exists = exists;
                    }
                    if t.right.key() == k {
                        t.right.exists = exists;
                    }
                }
                self.reload_matching(&rec.file, None, ctx);
            }
        }
        self.stale = true;
        self.msg = "Guardado deshecho: el archivo volvió a su contenido anterior".into();
    }

    /// Elige dos archivos cualesquiera y los abre en una pestaña.
    pub fn pick_two_files(&mut self, ctx: &egui::Context) {
        if let Some(a) = rfd::FileDialog::new()
            .set_title("Archivo de la izquierda")
            .pick_file()
        {
            if let Some(b) = rfd::FileDialog::new()
                .set_title("Archivo de la derecha")
                .pick_file()
            {
                self.open_tab(local_ref(&a), local_ref(&b), ctx);
            }
        }
    }

    // ───────────── Vista de una pestaña ─────────────
    //
    // Arriba, las opciones que valen para los dos archivos. Debajo, un panel por lado
    // (alineado con su columna del diff) con todo lo que es de ese archivo: cambiarlo,
    // guardarlo, buscar, ir a línea, pasar líneas hacia él, metadatos y saltos de línea.

    pub fn file_view(&mut self, ui: &mut Ui, idx: usize) {
        let ti = idx - 1;
        let ctx = ui.ctx().clone();
        if self.tabs[ti].diff.is_none() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label("Cargando los archivos…");
            });
            return;
        }

        let busy = self.busy();
        let tab_id = self.tabs[ti].id;
        let (lref, rref) = (self.tabs[ti].left.clone(), self.tabs[ti].right.clone());
        let (can_l, can_r) = (lref.spec.writable(), rref.spec.writable());
        let (lkey, rkey) = (lref.key(), rref.key());
        let diff_highlight = self.diff_highlight;
        let file_font = self.file_font();
        let hl_pending = self.tabs[ti].hl_rx.is_some();
        // Con un diálogo encima no se edita el archivo que queda detrás.
        let modal_open = self.tab_confirm.is_some()
            || self.path_prompt.is_some()
            || self.copy_prompt.is_some()
            || self.branch_prompt.is_some()
            || self.ext_prompt.is_some()
            || self.manage_prompt.is_some()
            || self.remote_browse.is_some()
            || self.site_manager
            || self.site_editor.is_some()
            || self.show_shortcuts
            || self.show_about
            || self.show_help
            || self.show_preferences
            || self.updates.is_open();

        // Último guardado de alguno de estos archivos que se puede deshacer.
        let undo_save_idx = self.journal.iter().rposition(|rec| {
            let k = rec.file.key();
            k == lkey || k == rkey
        });
        let undo_save_tip = undo_save_idx
            .map(|i| {
                let rec = &self.journal[i];
                format!(
                    "Restaura «{}» ({}) a como estaba antes de guardar a las {}",
                    rec.file.rel.display(),
                    if rec.left { "izquierda" } else { "derecha" },
                    rec.when
                )
            })
            .unwrap_or_default();

        let (mut discard, mut do_undo, mut do_redo, mut undo_save) = (false, false, false, false);
        let mut new_view: Option<(bool, usize)> = None;
        // Hay que volver a calcular el resaltado (se editó o se fusionó algo).
        let mut hl_stale = false;
        let mut new_hl: Option<bool> = None;
        let mut new_wrap: Option<bool> = None;
        let mut nav: Option<bool> = None; // Some(true) = siguiente
        let mut meta_act: Option<MetaAct> = None;
        let mut act = DiffAction::default();
        let (mut out_l, mut out_r) = (SideOut::default(), SideOut::default());

        // Atajos: Ctrl+Z / Ctrl+Y deshacer y rehacer; F4 / Alt+↑↓ diferencias; Ctrl+F buscar;
        // Ctrl+G ir a línea; F3 siguiente coincidencia (Mayús+F3 anterior).
        let keys = ui.input(|i| {
            let z = i.key_pressed(egui::Key::Z) && i.modifiers.command;
            let y = i.key_pressed(egui::Key::Y) && i.modifiers.command;
            let f4 = i.key_pressed(egui::Key::F4) && !i.modifiers.alt;
            let down = i.modifiers.alt && i.key_pressed(egui::Key::ArrowDown);
            let up = i.modifiers.alt && i.key_pressed(egui::Key::ArrowUp);
            let f3 = i.key_pressed(egui::Key::F3);
            Keys {
                undo: z && !i.modifiers.shift,
                redo: y || (z && i.modifiers.shift),
                next_diff: (f4 && !i.modifiers.shift) || down,
                prev_diff: (f4 && i.modifiers.shift) || up,
                find: i.modifiers.command && i.key_pressed(egui::Key::F),
                goto: i.modifiers.command && i.key_pressed(egui::Key::G),
                next_match: f3 && !i.modifiers.shift,
                prev_match: f3 && i.modifiers.shift,
                save: i.modifiers.command && i.key_pressed(egui::Key::S),
            }
        });

        {
            let Some(d) = self.tabs[ti].diff.as_mut() else {
                return;
            };
            let dirty = d.dirty_l || d.dirty_r;

            // ───── Opciones de ambos archivos ─────
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("+{}", d.added)).color(egui::Color32::from_rgb(70, 190, 120)));
                ui.label(RichText::new(format!("-{}", d.removed)).color(egui::Color32::from_rgb(240, 90, 90)));
                if dirty {
                    ui.label(RichText::new("Cambios sin guardar").color(warn_color(ui.visuals().dark_mode)));
                }
                ui.separator();
                if icon_button(ui, Icon::Undo, "Deshacer", d.can_undo())
                    .on_hover_text("Deshace la última edición o fusión aún sin guardar (Ctrl+Z).")
                    .clicked()
                {
                    do_undo = true;
                }
                if icon_button(ui, Icon::Redo, "Rehacer", d.can_redo())
                    .on_hover_text("Ctrl+Y")
                    .clicked()
                {
                    do_redo = true;
                }
                if ui
                    .add_enabled(dirty && !busy, egui::Button::new("Descartar todo"))
                    .on_hover_text("Vuelve a cargar los archivos de ambos lados")
                    .clicked()
                {
                    discard = true;
                }
                ui.separator();
                if ui
                    .add_enabled(undo_save_idx.is_some() && !dirty && !busy, egui::Button::new("Deshacer guardado"))
                    .on_hover_text(if undo_save_idx.is_some() {
                        undo_save_tip.as_str()
                    } else {
                        "No hay guardados de estos archivos que deshacer en esta sesión"
                    })
                    .clicked()
                {
                    undo_save = true;
                }
                ui.separator();
                let both = d.editable && d.info_l.is_some() && d.info_r.is_some();
                ui.label("Igualar saltos de línea:");
                if ui
                    .add_enabled(both && can_r, egui::Button::new("Derecha como la izquierda"))
                    .on_hover_text("Usa en la derecha el estilo de saltos de línea de la izquierda (se aplica al guardar)")
                    .clicked()
                {
                    meta_act = Some(MetaAct::Match(false));
                }
                if ui
                    .add_enabled(both && can_l, egui::Button::new("Izquierda como la derecha"))
                    .on_hover_text("Usa en la izquierda el estilo de saltos de línea de la derecha (se aplica al guardar)")
                    .clicked()
                {
                    meta_act = Some(MetaAct::Match(true));
                }
            });

            // Las diferencias se recalculan al dejar de escribir, no en cada tecla.
            if let Some(t) = d.last_edit {
                let now = ui.input(|i| i.time);
                let wait = 0.30 - (now - t);
                if wait <= 0.0 {
                    d.refresh_diff();
                    hl_stale = true;
                } else {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs_f64(wait));
                }
            }

            // Opciones comunes: resaltado, forma de ver el código y navegación.
            ui.horizontal_wrapped(|ui| {
                let mut hl = diff_highlight;
                if ui
                    .checkbox(&mut hl, "Resaltar sintaxis")
                    .on_hover_text("Colorea el código de ambos archivos según su tipo.\nSe calcula en segundo plano para no retrasar la carga.")
                    .changed()
                {
                    new_hl = Some(hl);
                }
                if hl_pending {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new("Resaltando…").weak().size(12.0));
                }
                let mut wrap = d.wrap;
                if ui
                    .checkbox(&mut wrap, "Ajustar líneas (Word Wrap)")
                    .on_hover_text("Ajusta las líneas largas al ancho del panel (word wrap).\nDesactivado, el texto se desplaza horizontalmente.")
                    .changed()
                {
                    new_wrap = Some(wrap);
                }
                ui.separator();
                ui.label(RichText::new("Ver:").strong());
                let mut all = d.show_all;
                ui.selectable_value(&mut all, true, "Todo el código")
                    .on_hover_text("Muestra el contenido completo de ambos archivos, con las diferencias resaltadas.");
                ui.selectable_value(&mut all, false, "Solo diferencias")
                    .on_hover_text("Oculta las líneas iguales (clic en «···» para mostrarlas).\nLas líneas que acabas de pasar siguen visibles.");
                let mut ctx_lines = d.context;
                if !all {
                    ui.label("con");
                    egui::ComboBox::new("ctx_lines", "")
                        .width(95.0)
                        .selected_text(format!("{ctx_lines} líneas"))
                        .show_ui(ui, |ui| {
                            for n in [0usize, 1, 2, 3, 5, 10, 20] {
                                ui.selectable_value(&mut ctx_lines, n, format!("{n} líneas"));
                            }
                        });
                    ui.label("de contexto");
                }
                if all != d.show_all || ctx_lines != d.context {
                    new_view = Some((all, ctx_lines));
                }
                ui.separator();
                let n = d.hunks.len();
                let can_nav = n > 0 && d.note.is_none();
                if icon_button(ui, Icon::ArrowU, "Anterior", can_nav)
                    .on_hover_text("Diferencia anterior (Mayús+F4 o Alt+Flecha arriba)")
                    .clicked()
                {
                    nav = Some(false);
                }
                if icon_button(ui, Icon::ArrowD, "Siguiente", can_nav)
                    .on_hover_text("Diferencia siguiente (F4 o Alt+Flecha abajo)")
                    .clicked()
                {
                    nav = Some(true);
                }
                let text = match (n, d.current_hunk()) {
                    (0, _) => "Sin diferencias".to_string(),
                    (n, Some(h)) => format!("Diferencia {} de {n}", h + 1),
                    (n, None) => format!("{n} diferencias"),
                };
                ui.label(RichText::new(text).weak());
            });
            let diffs = d.meta_diffs();
            if d.note.is_none() && !diffs.is_empty() {
                ui.label(
                    RichText::new(format!("Difieren: {}", diffs.join(", ")))
                        .color(warn_color(ui.visuals().dark_mode))
                        .size(12.5),
                );
            }
            ui.separator();

            // ───── Un panel por archivo, alineado con su columna ─────
            let total = ui.available_width();
            let gut = if d.editable { 58.0 } else { 2.0 };
            let w = ((total - gut) / 2.0).max(220.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(w);
                        side_panel(ui, true, d, &lref, can_l, busy, &mut out_l, &self.sites);
                    });
                    ui.add_space(gut);
                    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(w);
                        side_panel(ui, false, d, &rref, can_r, busy, &mut out_r, &self.sites);
                    });
                });
            });
            ui.add_space(4.0);

            let has_marks = !d.applied_l.is_empty() || !d.applied_r.is_empty();
            let n_diffs = d.added + d.removed;
            if let Some(note) = &d.note {
                ui.label(RichText::new(note).weak());
            } else {
                if n_diffs == 0 {
                    let text = if has_marks {
                        "Ya no hay diferencias de texto: ambos lados quedaron iguales.".to_string()
                    } else if diffs.is_empty() {
                        "El contenido es idéntico, incluidos saltos de línea y metadatos."
                            .to_string()
                    } else {
                        format!("El texto es igual, pero difieren: {}.", diffs.join(", "))
                    };
                    let color = if diffs.is_empty() {
                        ui.visuals().weak_text_color()
                    } else {
                        warn_color(ui.visuals().dark_mode)
                    };
                    ui.label(RichText::new(text).color(color));
                }
                if !d.editable {
                    ui.label(
                        RichText::new("Vista de solo lectura: un archivo no es UTF-8. Puedes copiarlo completo.")
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(12.0),
                    );
                } else {
                    ui.label(
                        RichText::new(
                            "Haz clic en el texto para escribir directamente; el cursor y la selección funcionan como en un editor. Doble clic: palabra · Clic en el margen o Ctrl+clic: fila · Doble clic en el margen: bloque · Flechas ◀ ▶: pasar el bloque · En turquesa: lo que pasaste · Ctrl+F buscar · Ctrl+G ir a línea",
                        )
                        .weak()
                        .size(12.0),
                    );
                    // La misma vista alineada sirve para ver las diferencias y editar.
                    if !modal_open {
                        act = paint_diff_with_font(ui, d, can_l, can_r, &file_font);
                    }
                }
            }
        }

        // ───── Acciones (fuera del préstamo de la vista) ─────
        if let Some(h) = new_hl {
            self.diff_highlight = h;
            for t in self.tabs.iter_mut() {
                if let Some(d) = t.diff.as_mut() {
                    d.highlight = h;
                }
                if h {
                    t.hl_done = false;
                }
            }
        }
        if let Some(w) = new_wrap {
            self.diff_wrap = w;
            for t in self.tabs.iter_mut() {
                if let Some(d) = t.diff.as_mut() {
                    d.wrap = w;
                }
            }
        }
        let go_next = nav == Some(true) || keys.next_diff;
        let go_prev = nav == Some(false) || keys.prev_diff;
        if let Some(d) = self.tabs[ti].diff.as_mut() {
            for a in [meta_act.take(), out_l.meta.take(), out_r.meta.take()]
                .into_iter()
                .flatten()
            {
                match a {
                    MetaAct::Eol(left, eol) => d.set_eol(left, eol),
                    MetaAct::Trail(left, on) => d.set_trailing(left, on),
                    MetaAct::Match(target_left) => {
                        let (eol, trail) = if target_left {
                            (d.eol_r, d.trail_r)
                        } else {
                            (d.eol_l, d.trail_l)
                        };
                        d.set_eol(target_left, eol);
                        d.set_trailing(target_left, trail);
                    }
                }
            }
            // Atajos de búsqueda: actúan sobre el último lado en el que se hizo clic.
            let side = d.focus_left;
            if keys.find {
                let s = d.search_mut(side);
                s.open = true;
                s.focus = true;
            }
            if keys.goto {
                let s = d.search_mut(side);
                s.goto_open = true;
                s.goto_focus = true;
            }
            if keys.next_match {
                d.search_step(side, true);
            } else if keys.prev_match {
                d.search_step(side, false);
            }
            if go_next {
                d.goto_next();
            } else if go_prev {
                d.goto_prev();
            }
            if let Some((all, ctx_lines)) = new_view {
                self.diff_show_all = all;
                self.diff_context = ctx_lines;
                d.set_view(all, ctx_lines);
            }
            if keys.undo || do_undo {
                d.undo();
                hl_stale = true;
            }
            if keys.redo || do_redo {
                d.redo();
                hl_stale = true;
            }
            // Ctrl+S: guarda el lado izquierdo si tiene cambios; si no, el derecho.
            if keys.save && !busy {
                if d.dirty_l {
                    out_l.save = true;
                } else if d.dirty_r {
                    out_r.save = true;
                }
            }
            // Pasar líneas: el panel izquierdo las trae hacia la izquierda y el derecho hacia la derecha.
            if out_l.sel {
                d.apply_selection(false);
                hl_stale = true;
            } else if out_r.sel {
                d.apply_selection(true);
                hl_stale = true;
            } else if let Some(to_right) = act.apply_sel {
                d.apply_selection(to_right);
                hl_stale = true;
            }
            if let Some((h, to_right)) = act.hunk {
                d.apply_hunk(h, to_right);
                hl_stale = true;
            }
        }
        // Resaltado de sintaxis en segundo plano para la vista alineada.
        if hl_stale {
            self.tabs[ti].hl_done = false;
        }
        if self.diff_highlight
            && !hl_pending
            && self.tabs[ti].hl_rx.is_none()
            && !self.tabs[ti].hl_done
        {
            let snap = self.tabs[ti]
                .diff
                .as_ref()
                .map(|d| (d.edit_version, d.buf_l.clone(), d.buf_r.clone()));
            if let Some((version, ltext, rtext)) = snap {
                self.tabs[ti].hl_version = version;
                let rx = spawn_highlight(ltext, lref.name(), rtext, rref.name(), &ctx);
                self.tabs[ti].hl_rx = Some(rx);
            }
        }
        if out_l.save {
            self.start_save(tab_id, true, &ctx);
        }
        if out_r.save {
            self.start_save(tab_id, false, &ctx);
        }
        if undo_save {
            if let Some(i) = undo_save_idx {
                self.undo_save(i, &ctx);
            }
        }
        if discard {
            self.reload_tab(tab_id, &ctx);
        }
        if out_r.copy {
            self.copy_whole(tab_id, true, &ctx); // izquierda → derecha
        } else if out_l.copy {
            self.copy_whole(tab_id, false, &ctx); // derecha → izquierda
        }
        for (left, ch) in [(true, out_l.change.take()), (false, out_r.change.take())] {
            let Some(ch) = ch else {
                continue;
            };
            match ch {
                FileChange::Local(p) => self.change_file(tab_id, left, local_ref(&p), &ctx),
                FileChange::Server => {
                    let cur = if left { &lref } else { &rref };
                    self.path_prompt = Some(PathPrompt {
                        tab_id,
                        left,
                        text: cur.rel.display().to_string(),
                        spec: None,
                    });
                }
                FileChange::Site(i) => {
                    let Some(site) = self.sites.get(i).cloned() else {
                        continue;
                    };
                    match Self::spec_from_site(&site) {
                        Ok(spec) => {
                            let cur = if left { &lref } else { &rref };
                            self.path_prompt = Some(PathPrompt {
                                tab_id,
                                left,
                                text: cur.rel.display().to_string(),
                                spec: Some(spec),
                            });
                        }
                        Err(e) => self.msg = e,
                    }
                }
            }
        }
    }
}

// ───────────────────────────── Piezas de la interfaz ─────────────────────────────

struct Keys {
    undo: bool,
    redo: bool,
    next_diff: bool,
    prev_diff: bool,
    find: bool,
    goto: bool,
    next_match: bool,
    prev_match: bool,
    save: bool,
}

/// Lo que se pidió en el panel de un lado.
#[derive(Default)]
struct SideOut {
    save: bool,
    /// Pasar las líneas seleccionadas hacia este lado.
    sel: bool,
    /// Reemplazar este archivo por el del otro lado.
    copy: bool,
    change: Option<FileChange>,
    meta: Option<MetaAct>,
}

/// Panel de un archivo (izquierdo o derecho): todo lo que es de ese lado.
fn side_panel(
    ui: &mut Ui,
    left: bool,
    d: &mut DiffView,
    f: &FileRef,
    can: bool,
    busy: bool,
    out: &mut SideOut,
    remote_profiles: &[Profile],
) {
    let title = if left { "Izquierda" } else { "Derecha" };
    let other = if left { "la derecha" } else { "la izquierda" };
    let syntax = if left {
        d.syntax_l.clone()
    } else {
        d.syntax_r.clone()
    };
    // El panel de columnas usa espaciado 0 para alinearse; aquí lo restauramos
    // para que el nombre, el lenguaje y el botón no queden pegados.
    ui.spacing_mut().item_spacing.x = 6.0;
    if let Some(ch) = pane_header(ui, title, f, syntax.as_deref(), remote_profiles) {
        out.change = Some(ch);
    }

    let dirty_any = d.dirty_l || d.dirty_r;
    let has_text = d.note.is_none();
    let has_sel = d.editable && d.selection_has_changes();
    let toward = if left { Icon::ArrowL } else { Icon::ArrowR };
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(d.dirty(left) && !busy && can, egui::Button::new("Guardar cambios"))
            .on_hover_text("Guarda los cambios de este archivo (Ctrl+S). Se activa solo si hay cambios pendientes.")
            .clicked()
        {
            out.save = true;
        }
        if ui
            .add_enabled(has_text, egui::Button::new("Buscar"))
            .on_hover_text("Buscar texto en este archivo (Ctrl+F)")
            .clicked()
        {
            let s = d.search_mut(left);
            s.open = !s.open;
            s.focus = s.open;
        }
        if ui
            .add_enabled(has_text, egui::Button::new("Ir a línea"))
            .on_hover_text("Ir a una línea de este archivo (Ctrl+G)")
            .clicked()
        {
            let s = d.search_mut(left);
            s.goto_open = !s.goto_open;
            s.goto_focus = s.goto_open;
        }
        ui.separator();
        if icon_button(ui, toward, "Pasar selección", has_sel && can)
            .on_hover_text(format!("Pasa las líneas seleccionadas de {other} a este archivo"))
            .clicked()
        {
            out.sel = true;
        }
        if icon_button(ui, toward, "Copiar archivo completo", !dirty_any && !busy && can)
            .on_hover_text(format!("Reemplaza este archivo por el de {other}"))
            .clicked()
        {
            out.copy = true;
        }
    });

    if d.search(left).open {
        search_bar(ui, d, left);
    }
    if d.search(left).goto_open {
        goto_bar(ui, d, left);
    }
    if has_text {
        side_meta(ui, d, left, can, out);
    }
}

/// Barra de búsqueda de un lado.
fn search_bar(ui: &mut Ui, d: &mut DiffView, left: bool) {
    let (mut changed, mut step, mut close) = (false, None::<bool>, false);
    {
        let s = d.search_mut(left);
        ui.horizontal(|ui| {
            ui.label("Buscar:");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut s.query)
                    .desired_width(150.0)
                    .hint_text("texto…"),
            );
            if s.focus {
                resp.request_focus();
                s.focus = false;
            }
            if resp.changed() {
                changed = true;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                step = Some(!ui.input(|i| i.modifiers.shift));
                resp.request_focus();
            }
            if ui
                .checkbox(&mut s.case, "Aa")
                .on_hover_text("Distinguir mayúsculas y minúsculas")
                .changed()
            {
                changed = true;
            }
            if icon_only(ui, Icon::ArrowU, "Coincidencia anterior").clicked() {
                step = Some(false);
            }
            if icon_only(ui, Icon::ArrowD, "Coincidencia siguiente").clicked() {
                step = Some(true);
            }
            let label = if s.query.is_empty() {
                String::new()
            } else if s.matches.is_empty() {
                "Sin resultados".to_string()
            } else {
                format!("{} de {}", s.cur.map_or(0, |c| c + 1), s.matches.len())
            };
            ui.label(RichText::new(label).weak().size(12.0));
            if icon_only(ui, Icon::Close, "Cerrar la búsqueda").clicked() {
                close = true;
            }
        });
    }
    if changed {
        d.run_search(left, false);
        d.search_jump(left);
    }
    if let Some(next) = step {
        d.search_step(left, next);
    }
    if close {
        d.search_mut(left).open = false;
    }
}

/// Barra «Ir a línea» de un lado.
fn goto_bar(ui: &mut Ui, d: &mut DiffView, left: bool) {
    let total = d.total_lines(left);
    let (mut go, mut close) = (false, false);
    {
        let s = d.search_mut(left);
        ui.horizontal(|ui| {
            ui.label("Ir a línea:");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut s.goto_text)
                    .desired_width(80.0)
                    .hint_text(format!("1 a {total}")),
            );
            if s.goto_focus {
                resp.request_focus();
                s.goto_focus = false;
            }
            if resp.changed() {
                s.goto_text.retain(|c| c.is_ascii_digit());
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui.button("Ir").clicked() {
                go = true;
            }
            if icon_only(ui, Icon::Close, "Cerrar").clicked() {
                close = true;
            }
        });
    }
    if go {
        let result = match d.search(left).goto_text.trim().parse::<usize>() {
            Ok(n) => d.goto_line(left, n),
            Err(_) => Err("Escribe un número de línea".to_string()),
        };
        d.search_mut(left).goto_err = result.err();
    }
    if let Some(e) = d.search(left).goto_err.clone() {
        ui.label(
            RichText::new(e)
                .color(warn_color(ui.visuals().dark_mode))
                .size(12.0),
        );
    }
    if close {
        let s = d.search_mut(left);
        s.goto_open = false;
        s.goto_err = None;
    }
}

/// Cabecera de un lado: nombre, ruta, lenguaje y menú «Cambiar archivo».
fn pane_header(
    ui: &mut Ui,
    label: &str,
    f: &FileRef,
    syntax: Option<&str>,
    sites: &[Profile],
) -> Option<FileChange> {
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label).strong());
        ui.add(egui::Label::new(RichText::new(f.name()).strong()).truncate())
            .on_hover_text(f.key());
        if !f.exists {
            ui.label(
                RichText::new("(no existe: se creará al guardar)")
                    .color(warn_color(ui.visuals().dark_mode))
                    .size(12.0),
            );
        }
        if let Some(s) = syntax {
            ui.label(RichText::new(s).weak().size(12.0));
        }
        ui.menu_button("Cambiar archivo", |ui| {
            if ui.button("Elegir archivo local…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_file() {
                    out = Some(FileChange::Local(p));
                }
                ui.close_menu();
            }
            if f.spec.is_remote() && ui.button("Ruta en el servidor…").clicked() {
                out = Some(FileChange::Server);
                ui.close_menu();
            }
            if !sites.is_empty() {
                ui.separator();
                ui.menu_button("Desde un sitio guardado", |ui| {
                    for (i, site) in sites.iter().enumerate() {
                        let kind = match site.kind.as_str() {
                            "sftp" => "SFTP",
                            "ftp" => "FTP",
                            _ => "local",
                        };
                        if ui
                            .button(format!("{} ({kind})", site.name))
                            .on_hover_text(
                                "Pide la ruta del archivo en este sitio y lo carga en este lado",
                            )
                            .clicked()
                        {
                            out = Some(FileChange::Site(i));
                            ui.close_menu();
                        }
                    }
                });
            }
        });
    });
    ui.add(egui::Label::new(RichText::new(elide(&f.key(), 70)).weak().size(11.0)).truncate())
        .on_hover_text(f.key());
    out
}

const META_LABELS: [&str; 7] = [
    "Tamaño",
    "Modificado",
    "Permisos",
    "Saltos de línea",
    "Fin de archivo",
    "Codificación",
    "Líneas",
];

/// Valores de la tabla de metadatos de un lado (`None` si el archivo no existe).
fn meta_fields(d: &DiffView, left: bool) -> Option<[String; 7]> {
    let i = d.info(left)?;
    let eol = d.eol_now(left).unwrap_or(i.eol).label();
    let eol = if d.dirty(left) {
        format!("{eol} (al guardar)")
    } else {
        eol
    };
    let fin = if d.final_newline_now(left).unwrap_or(i.final_newline) {
        "Con salto de línea final"
    } else {
        "Sin salto de línea final"
    };
    let enc = if !i.utf8 {
        "No es UTF-8"
    } else if i.bom {
        "UTF-8 con BOM"
    } else {
        "UTF-8"
    };
    let modified = fmt_time(i.stat.modified);
    Some([
        format!("{} ({} bytes)", human(i.stat.size), i.stat.size),
        if modified.is_empty() {
            "—".into()
        } else {
            modified
        },
        i.stat.mode.map_or("—".to_string(), |m| format!("{m:04o}")),
        eol,
        fin.to_string(),
        enc.to_string(),
        i.lines.to_string(),
    ])
}

/// Metadatos de UN archivo (lo que difiere del otro, en naranja) y botones para convertir
/// sus saltos de línea.
fn side_meta(ui: &mut Ui, d: &DiffView, left: bool, can: bool, out: &mut SideOut) {
    let (mine, other) = (meta_fields(d, left), meta_fields(d, !left));
    let id = if left { "meta_izq" } else { "meta_der" };
    ui.push_id(id, |ui| {
        egui::CollapsingHeader::new("Metadatos y saltos de línea")
            .default_open(true)
            .show(ui, |ui| {
                let normal = ui.visuals().text_color();
                match &mine {
                    None => {
                        ui.label(RichText::new("El archivo no existe todavía.").weak());
                    }
                    Some(vals) => {
                        egui::Grid::new(id)
                            .num_columns(2)
                            .spacing([20.0, 3.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (k, name) in META_LABELS.iter().enumerate() {
                                    let differs =
                                        other.as_ref().is_some_and(|o| o[k] != vals[k]) && k != 6;
                                    let color = if differs {
                                        warn_color(ui.visuals().dark_mode)
                                    } else {
                                        normal
                                    };
                                    ui.label(*name);
                                    ui.label(RichText::new(&vals[k]).color(color));
                                    ui.end_row();
                                }
                            });
                    }
                }
                let ok = d.editable && can && d.info(left).is_some();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(ok, egui::Button::new("Pasar a LF"))
                        .on_hover_text(
                            "Convierte los saltos de línea a LF (Unix y macOS) al guardar",
                        )
                        .clicked()
                    {
                        out.meta = Some(MetaAct::Eol(left, "\n"));
                    }
                    if ui
                        .add_enabled(ok, egui::Button::new("Pasar a CRLF"))
                        .on_hover_text("Convierte los saltos de línea a CRLF (Windows) al guardar")
                        .clicked()
                    {
                        out.meta = Some(MetaAct::Eol(left, "\r\n"));
                    }
                    let trailing = d.final_newline_now(left).unwrap_or(true);
                    let text = if trailing {
                        "Quitar salto final"
                    } else {
                        "Poner salto final"
                    };
                    if ui.add_enabled(ok, egui::Button::new(text)).clicked() {
                        out.meta = Some(MetaAct::Trail(left, !trailing));
                    }
                });
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Al pasar el ratón por una pestaña de archivo el cursor es de mano,
    /// no el cursor de escritura del editor.
    #[test]
    fn la_pestana_muestra_cursor_de_mano() {
        let mut app = App::new();
        app.tabs.clear();
        app.next_tab_id = 1;
        let f = |name: &str| FileRef {
            spec: Spec::Local(PathBuf::from("/tmp")),
            rel: PathBuf::from(name),
            exists: true,
        };
        app.tabs.push(FileTab {
            id: 1,
            left: f("a.txt"),
            right: f("b.txt"),
            diff: Some(DiffView::from_texts("uno\n", "dos\n", true, true, true)),
            rx: None,
            hl_rx: None,
            hl_done: true,
            hl_version: 0,
            stamp_l: None,
            stamp_r: None,
            ext_l: false,
            ext_r: false,
        });
        app.active = 1;

        let ctx = egui::Context::default();
        let mut run = || {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
                events: vec![egui::Event::PointerMoved(pos2(220.0, 12.0))],
                ..Default::default()
            };
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.tab_bar(ui);
                });
            })
        };
        // La primera pasada coloca los widgets; la segunda ya conoce el hover.
        let _ = run();
        let out = run();
        assert_eq!(
            out.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand,
            "la pestaña debe mostrar el cursor de mano"
        );
    }

    /// Carpeta temporal propia para cada prueba.
    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mirror-mirror-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn tab_with_files(dir: &Path, dv: DiffView) -> App {
        let mut app = App::new();
        app.tabs.clear();
        app.next_tab_id = 1;
        let f = |name: &str| FileRef {
            spec: Spec::Local(dir.to_path_buf()),
            rel: PathBuf::from(name),
            exists: true,
        };
        let mut tab = FileTab {
            id: 1,
            left: f("a.txt"),
            right: f("b.txt"),
            diff: Some(dv),
            rx: None,
            hl_rx: None,
            hl_done: true,
            hl_version: 0,
            stamp_l: None,
            stamp_r: None,
            ext_l: false,
            ext_r: false,
        };
        tab.reset_stamps();
        app.tabs.push(tab);
        app.active = 1;
        app.last_watch = None;
        app
    }

    #[test]
    fn detecta_cambio_externo_y_pide_recargar() {
        let dir = tmpdir("detecta");
        let (pa, pb) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());

        assert!(
            app.tabs[0].ext_l,
            "debe detectar el cambio del lado izquierdo"
        );
        let c = app.ext_prompt.as_ref().expect("debe pedir confirmación");
        assert_eq!(c.tab_id, 1);
        assert!(c.left && !c.right);

        // Recargar relee el archivo del disco.
        let ctx = egui::Context::default();
        app.accept_external_change(&ctx);
        assert!(app.ext_prompt.is_none());
        let d = app.tabs[0].diff.as_ref().unwrap();
        assert_eq!(d.buf_l, "uno\ndos\n");
        assert!(!d.dirty_l);
        assert_eq!(app.tabs[0].stamp_l, file_stamp(&pa));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_avisa_si_la_pestana_no_tiene_el_foco() {
        let dir = tmpdir("sin-foco");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );
        app.active = 0;

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());
        assert!(app.tabs[0].ext_l);
        assert!(app.ext_prompt.is_none(), "sin foco no debe abrir el aviso");

        // Al volver a la pestaña sí se pregunta.
        app.active = 1;
        app.last_watch = None;
        app.poll_external_changes(&egui::Context::default());
        assert!(
            app.ext_prompt.is_some(),
            "al enfocar la pestaña debe avisar"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recargar_un_lado_conserva_ediciones_del_otro() {
        let dir = tmpdir("conserva");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut dv = DiffView::from_texts("uno\n", "uno\n", true, true, true);
        dv.set_caret(false, 0, 0, false);
        dv.insert_text("editado ", 0.0);
        assert!(dv.dirty_r);
        let mut app = tab_with_files(&dir, dv);

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());
        app.accept_external_change(&egui::Context::default());

        let d = app.tabs[0].diff.as_ref().unwrap();
        assert_eq!(d.buf_l, "uno\ndos\n", "el lado cambiado se relee");
        assert!(
            d.buf_r.contains("editado"),
            "el otro lado conserva sus ediciones"
        );
        assert!(d.dirty_r, "el otro lado sigue pendiente de guardar");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_recargar_actualiza_la_referencia() {
        let dir = tmpdir("no-recargar");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());
        assert!(app.ext_prompt.is_some());
        app.dismiss_external_change(1);
        assert!(app.ext_prompt.is_none());
        assert!(!app.tabs[0].ext_l);

        // No vuelve a preguntar por el mismo cambio.
        app.last_watch = None;
        app.poll_external_changes(&egui::Context::default());
        assert!(app.ext_prompt.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
