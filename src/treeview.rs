//! Listado inmediato de la estructura de cada carpeta.
//!
//! En cuanto se elige una carpeta (a la izquierda o a la derecha) se muestra su contenido
//! en el panel, sin esperar a pulsar «Comparar».

use crate::scan::{Entry, Meta, Status};
use crate::{
    paint_side, side_matches, status_color, status_text, App, DeletePrompt, DiffSide, ManageAct,
    ManagePrompt, ORANGE,
};
use eframe::egui::{self, vec2, FontId, Frame, RichText, Sense, Stroke, Ui};
use crate::remote;
use ignore::gitignore::Gitignore;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::SystemTime;

const TREE_ROW_H: f32 = 22.0;

/// Carga el matcher de .gitignore desde la raíz del repositorio.
fn load_gitignore(root: &Path) -> Option<Gitignore> {
    let gitignore_path = root.join(".gitignore");
    if gitignore_path.exists() {
        Gitignore::new(&gitignore_path).0.into()
    } else {
        None
    }
}

/// Carga el .gitignore que corresponde a un origen, si es una carpeta local.
fn gitignore_for(spec: Option<&remote::Spec>) -> Option<Gitignore> {
    match spec {
        Some(remote::Spec::Local(p)) => load_gitignore(p),
        _ => None,
    }
}

/// Filtra las filas según .gitignore si la opción está activada.
fn filter_gitignored(rows: &[TreeRow], matcher: Option<&Gitignore>, hide: bool) -> Vec<TreeRow> {
    let Some(matcher) = matcher else {
        return rows.to_vec();
    };
    if !hide {
        return rows.to_vec();
    }
    rows.iter()
        .filter(|r| {
            !matcher
                .matched_path_or_any_parents(r.rel.as_path(), r.is_dir)
                .is_ignore()
        })
        .cloned()
        .collect()
}

/// ¿Debe ocultarse esta fila de la comparación por .gitignore?
///
/// Se oculta solo si todos los lados en los que existe la fila la ignoran. Así
/// un archivo que existe a ambos lados y solo está ignorado en uno sigue visible.
pub fn hidden_by_gitignore(
    e: &Entry,
    gi_l: Option<&Gitignore>,
    hide_l: bool,
    gi_r: Option<&Gitignore>,
    hide_r: bool,
) -> bool {
    let hidden_on = |left: bool| -> Option<bool> {
        let (exists, gi, hide) = if left {
            (e.left.is_some(), gi_l, hide_l)
        } else {
            (e.right.is_some(), gi_r, hide_r)
        };
        if !exists {
            return None;
        }
        if !hide {
            return Some(false);
        }
        Some(gi.is_some_and(|m| {
            m.matched_path_or_any_parents(e.rel.as_path(), e.is_dir)
                .is_ignore()
        }))
    };
    let hl = hidden_on(true);
    let hr = hidden_on(false);
    (hl.is_some() || hr.is_some()) && hl.unwrap_or(true) && hr.unwrap_or(true)
}

/// Inserta las filas hijas justo debajo de su carpeta y actualiza el estado lazy.
fn insert_children(tree: &mut SideTree, dir: &Path, rows: Vec<TreeRow>) {
    tree.loaded.insert(dir.to_path_buf());
    let Some(pos) = tree.rows.iter().position(|r| r.rel == dir) else {
        return;
    };
    if tree.expand_all {
        for r in &rows {
            if r.is_dir {
                tree.expanded.insert(r.rel.clone());
            }
        }
    }
    tree.rows.splice(pos + 1..pos + 1, rows);
}

#[derive(Clone)]
pub struct TreeRow {
    pub rel: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub depth: usize,
}

#[derive(Default)]
pub struct SideTree {
    pub rows: Vec<TreeRow>,
    pub loading: bool,
    pub error: Option<String>,
    /// Texto que describe el origen (ruta o conexión).
    pub label: String,
    /// Carpetas desplegadas (como en un explorador de archivos). Por defecto todas contraídas.
    pub expanded: HashSet<PathBuf>,
    /// Carpetas cuyo contenido inmediato ya se cargó (incluye la raíz vacía).
    pub loaded: HashSet<PathBuf>,
    /// Carpetas cuyo contenido se está pidiendo en segundo plano.
    pub loading_dirs: HashSet<PathBuf>,
    /// «Expandir todo»: las carpetas que se carguen se desplegarán solas.
    pub expand_all: bool,
    /// Matcher para .gitignore (si el lado es un repo git local).
    pub gitignore: Option<Gitignore>,
    /// Si true, oculta archivos/carpetas que coincidan con .gitignore.
    pub hide_gitignored: bool,
    /// Elemento al que debe desplazarse el panel tras una búsqueda.
    pub scroll_to: Option<PathBuf>,
}

/// Resultado de un listado en segundo plano.
pub struct TreeMsg {
    pub left: bool,
    /// Se descarta si ya hay un listado más reciente de ese lado.
    pub gen: u64,
    /// Carpeta listada; vacía para la raíz.
    pub dir: PathBuf,
    pub res: Result<(Vec<TreeRow>, Option<Gitignore>), String>,
}

impl App {
    /// Lista (en segundo plano) la carpeta que hay en el formulario de un lado.
    pub fn list_side(&mut self, left: bool, ctx: &egui::Context) {
        let cfg = if left { &self.cfg_l } else { &self.cfg_r };
        let spec = match cfg.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = format!("{}: {e}", if left { "Izquierda" } else { "Derecha" });
                return;
            }
        };
        let gen = if left {
            self.tree_gen_l += 1;
            self.tree_gen_l
        } else {
            self.tree_gen_r += 1;
            self.tree_gen_r
        };
        let tree = if left { &mut self.tree_l } else { &mut self.tree_r };
        tree.loading = true;
        tree.error = None;
        tree.label = spec.describe();
        tree.rows.clear();
        tree.expanded.clear();
        tree.loaded.clear();
        tree.loading_dirs.clear();
        tree.expand_all = false;
        self.tree_mode = true;
        self.tree_selected.clear();
        self.tree_anchor = None;
        self.msg = "Listando carpeta…".into();

        let tx = self.tree_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<(Vec<TreeRow>, Option<Gitignore>), String> {
                let cancel = Arc::new(AtomicBool::new(false));
                let mut fs = remote::connect(&spec)?;
                // Solo el primer nivel: el resto se carga al desplegar cada carpeta.
                let listing = fs.list_children(Path::new(""), &cancel)?;
                // Si es un sistema de archivos local, intenta cargar .gitignore
                let gitignore = if let Some(local_path) = fs.local_path(Path::new("")) {
                    load_gitignore(&local_path)
                } else {
                    None
                };
                let rows = listing
                    .into_iter()
                    .map(|(rel, is_dir, meta)| TreeRow {
                        depth: rel.components().count().saturating_sub(1),
                        rel,
                        is_dir,
                        size: meta.size,
                        modified: meta.modified,
                    })
                    .collect();
                Ok((rows, gitignore))
            };
            let _ = tx.send(TreeMsg {
                left,
                gen,
                dir: PathBuf::new(),
                res: run(),
            });
            ctx.request_repaint();
        });
    }

    /// Recibe los listados que terminaron (raíz o una carpeta desplegada).
    pub fn poll_trees(&mut self) {
        while let Ok(msg) = self.tree_rx.try_recv() {
            let current = if msg.left {
                self.tree_gen_l
            } else {
                self.tree_gen_r
            };
            if msg.gen != current {
                continue;
            }
            let tree = if msg.left { &mut self.tree_l } else { &mut self.tree_r };
            tree.loading_dirs.remove(&msg.dir);
            let is_root = msg.dir.as_os_str().is_empty();
            if is_root {
                tree.loading = false;
            }
            match msg.res {
                Ok((rows, gitignore)) => {
                    if is_root {
                        self.msg = format!("{} elementos en la raíz", rows.len());
                        tree.rows = rows;
                        tree.expanded.clear();
                        tree.loaded.clear();
                        tree.loaded.insert(PathBuf::new());
                        tree.loading_dirs.clear();
                        tree.expand_all = false;
                        tree.gitignore = gitignore;
                        tree.error = None;
                    } else {
                        insert_children(tree, &msg.dir, rows);
                    }
                }
                Err(e) => {
                    if is_root {
                        tree.rows.clear();
                        tree.expanded.clear();
                        tree.loaded.clear();
                        tree.loading_dirs.clear();
                        tree.gitignore = None;
                        tree.error = Some(e);
                    } else {
                        // Evita reintentar en bucle una carpeta que no se pudo listar.
                        tree.loaded.insert(msg.dir.clone());
                        self.msg = e;
                    }
                }
            }
            self.tree_mode = true;
        }
    }

    /// Tras una comparación, el primer nivel de cada lado se deduce de sus
    /// resultados. Los niveles siguientes se cargan al desplegar (árbol diferido).
    pub fn fill_trees_from_entries(&mut self) {
        for left in [true, false] {
            let rows: Vec<TreeRow> = self
                .entries
                .iter()
                .filter(|e| e.depth == 0)
                .filter_map(|e| {
                    let m = if left { &e.left } else { &e.right };
                    m.as_ref().map(|m| TreeRow {
                        rel: e.rel.clone(),
                        is_dir: e.is_dir,
                        size: m.size,
                        modified: m.modified,
                        depth: e.depth,
                    })
                })
                .collect();
            let label = if left { &self.spec_l } else { &self.spec_r }
                .as_ref()
                .map(|s| s.describe())
                .unwrap_or_default();
            let gitignore = gitignore_for(if left {
                self.spec_l.as_ref()
            } else {
                self.spec_r.as_ref()
            });
            let tree = if left { &mut self.tree_l } else { &mut self.tree_r };
            tree.rows = rows;
            tree.label = label;
            tree.gitignore = gitignore;
            tree.loading = false;
            tree.error = None;
            tree.expanded.clear();
            tree.loaded.clear();
            tree.loaded.insert(PathBuf::new());
            tree.loading_dirs.clear();
            tree.expand_all = false;
        }
    }

    /// Pide en segundo plano el contenido de las carpetas desplegadas que aún
    /// no se han cargado. Así el árbol crece solo cuando el usuario lo pide.
    fn ensure_tree_loaded(&mut self, left: bool, ctx: &egui::Context) {
        let tree = if left { &mut self.tree_l } else { &mut self.tree_r };
        if tree.loading {
            return;
        }
        let mut want: Vec<PathBuf> = if tree.expand_all {
            tree.rows
                .iter()
                .filter(|r| r.is_dir)
                .map(|r| r.rel.clone())
                .collect()
        } else {
            tree.expanded.iter().cloned().collect()
        };
        want.retain(|d| !tree.loaded.contains(d) && !tree.loading_dirs.contains(d));
        // No abrir demasiadas peticiones a la vez (sobre todo en servidores remotos).
        let libres = 4usize.saturating_sub(tree.loading_dirs.len());
        want.truncate(libres);
        if want.is_empty() {
            return;
        }
        let spec = if left { self.spec_l.clone() } else { self.spec_r.clone() };
        let Some(spec) = spec else {
            return;
        };
        let gen = if left { self.tree_gen_l } else { self.tree_gen_r };
        for dir in want {
            tree.loading_dirs.insert(dir.clone());
            let tx = self.tree_tx.clone();
            let ctx = ctx.clone();
            let spec = spec.clone();
            std::thread::spawn(move || {
                let res = (|| -> Result<(Vec<TreeRow>, Option<Gitignore>), String> {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let mut fs = remote::connect(&spec)?;
                    let children = fs.list_children(&dir, &cancel)?;
                    let rows = children
                        .into_iter()
                        .map(|(rel, is_dir, meta)| TreeRow {
                            depth: rel.components().count().saturating_sub(1),
                            rel,
                            is_dir,
                            size: meta.size,
                            modified: meta.modified,
                        })
                        .collect();
                    Ok((rows, None))
                })();
                let _ = tx.send(TreeMsg {
                    left,
                    gen,
                    dir,
                    res,
                });
                ctx.request_repaint();
            });
        }
    }

    /// Los dos listados, lado a lado.
    pub fn tree_panes(&mut self, ui: &mut Ui) {
        let mut back_to_table = false;
        if !self.entries.is_empty() && self.tree_mode {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Cambiaste una carpeta: se muestra su contenido. Pulsa «Comparar» para compararlas.")
                        .color(ORANGE)
                        .size(12.5),
                );
                if ui.button("Ver la comparación anterior").clicked() {
                    back_to_table = true;
                }
            });
        } else if self.tree_l.rows.is_empty()
            && self.tree_r.rows.is_empty()
            && !self.tree_l.loading
            && !self.tree_r.loading
        {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                if self.scanning {
                    ui.heading("Comparando…");
                } else {
                    ui.heading("Elige una carpeta a cada lado");
                    ui.label(
                        RichText::new("Su contenido se lista al instante. Después pulsa «Comparar». Pueden ser carpetas locales o servidores SFTP/FTP.")
                            .weak(),
                    );
                }
            });
            ui.add_space(6.0);
        }
        if back_to_table {
            self.tree_mode = false;
            return;
        }

        if !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F))
            && self.search_prompt.is_none()
        {
            self.search_prompt = Some(crate::SearchPrompt::new());
        }

        // Barra de acciones para el modo árbol: crear y borrar.
        let writable_l = self
            .spec_l
            .as_ref()
            .map(|s| s.writable())
            .or_else(|| self.cfg_l.to_spec().ok().map(|s| s.writable()))
            .unwrap_or(false);
        let writable_r = self
            .spec_r
            .as_ref()
            .map(|s| s.writable())
            .or_else(|| self.cfg_r.to_spec().ok().map(|s| s.writable()))
            .unwrap_or(false);
        let mut want_delete: Option<Option<bool>> = None;
        let mut clear_sel = false;
        let mut sel_all = false;
        ui.horizontal_wrapped(|ui| {
            let mut root_manage: Option<ManagePrompt> = None;
            ui.menu_button("Nuevo", |ui| {
                if ui.add_enabled(writable_l, egui::Button::new("Carpeta en la izquierda…")).clicked() {
                    root_manage = Some(ManagePrompt {
                        left: true,
                        act: ManageAct::NewDir,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: true,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
                if ui.add_enabled(writable_r, egui::Button::new("Carpeta en la derecha…")).clicked() {
                    root_manage = Some(ManagePrompt {
                        left: false,
                        act: ManageAct::NewDir,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: true,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(writable_l, egui::Button::new("Archivo en la izquierda…")).clicked() {
                    root_manage = Some(ManagePrompt {
                        left: true,
                        act: ManageAct::NewFile,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: false,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
                if ui.add_enabled(writable_r, egui::Button::new("Archivo en la derecha…")).clicked() {
                    root_manage = Some(ManagePrompt {
                        left: false,
                        act: ManageAct::NewFile,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: false,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Crea una carpeta o un archivo en la raíz de un lado");
            if let Some(p) = root_manage {
                self.manage_prompt = Some(p);
            }
            ui.separator();
            ui.label(format!("{} seleccionados", self.tree_selected.len()));
            let any = !self.tree_selected.is_empty() && (writable_l || writable_r);
            let del_btn = ui
                .add_enabled(any, egui::Button::new("Borrar selección…"))
                .on_hover_text("Borra de un lado o de ambos los archivos y carpetas seleccionados");
            #[cfg(test)]
            {
                self.dbg.toolbar_delete = Some(del_btn.rect);
            }
            if del_btn.clicked() {
                want_delete = Some(None);
            }
            if ui
                .add_enabled(!self.tree_selected.is_empty(), egui::Button::new("Limpiar"))
                .clicked()
            {
                clear_sel = true;
            }
            if ui
                .button("Seleccionar todo")
                .on_hover_text("Selecciona todos los elementos de ambos lados (también Ctrl+A)")
                .clicked()
            {
                sel_all = true;
            }
            ui.separator();
            // Checkbox "Ocultar .gitignore" por lado (solo si hay .gitignore en ese lado).
            if self.tree_l.gitignore.is_some() {
                ui.checkbox(&mut self.tree_l.hide_gitignored, "Ocultar .gitignore (izq)")
                    .on_hover_text("Oculta archivos y carpetas listados en .gitignore de la izquierda");
            }
            if self.tree_r.gitignore.is_some() {
                ui.checkbox(&mut self.tree_r.hide_gitignored, "Ocultar .gitignore (der)")
                    .on_hover_text("Oculta archivos y carpetas listados en .gitignore de la derecha");
            }
        });
        if clear_sel {
            self.tree_selected.clear();
            self.tree_anchor = None;
        }
        let ctrl_a = !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A));
        if sel_all || ctrl_a {
            self.tree_selected.clear();
            for r in self.tree_l.rows.iter().chain(self.tree_r.rows.iter()) {
                self.tree_selected.insert(r.rel.clone());
            }
            self.tree_anchor = None;
        }
        // Tecla Supr: borrar la selección del árbol.
        if !self.tree_selected.is_empty()
            && (writable_l || writable_r)
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            want_delete = Some(None);
        }
        ui.add_space(2.0);
        ui.label(
            RichText::new("Clic: seleccionar · Ctrl+clic: varios · Mayús+clic: rango · Supr: borrar")
                .weak()
                .size(12.0),
        );

        let entries = &self.entries;
        let diffs = paths_with_diffs(entries);
        let can_l = self.spec_l.as_ref().is_some_and(|s| s.writable());
        let can_r = self.spec_r.as_ref().is_some_and(|s| s.writable());
        let spec_l_label = self.spec_l.as_ref().map(|s| s.describe()).unwrap_or_default();
        let spec_r_label = self.spec_r.as_ref().map(|s| s.describe()).unwrap_or_default();
        
        // Filtro por panel de referencia: el lado opuesto solo muestra lo que
        // también existe en el lado elegido.
        let present: HashSet<PathBuf> = entries
            .iter()
            .filter(|e| side_matches(e, self.diff_side))
            .map(|e| e.rel.clone())
            .collect();
        let mut rows_l = self.tree_l.rows.clone();
        let mut rows_r = self.tree_r.rows.clone();
        match self.diff_side {
            DiffSide::Both => {}
            DiffSide::Left => rows_r.retain(|r| present.contains(&r.rel)),
            DiffSide::Right => rows_l.retain(|r| present.contains(&r.rel)),
        }

        // Aplica filtro .gitignore antes de mostrar
        let filtered_l = filter_gitignored(&rows_l, self.tree_l.gitignore.as_ref(), self.tree_l.hide_gitignored);
        let filtered_r = filter_gitignored(&rows_r, self.tree_r.gitignore.as_ref(), self.tree_r.hide_gitignored);
        
        // Guardamos las filas filtradas temporalmente para el árbol
        let orig_l = std::mem::replace(&mut self.tree_l.rows, filtered_l);
        let orig_r = std::mem::replace(&mut self.tree_r.rows, filtered_r);
        
        ui.columns(2, |c| {
            if let Some(p) = tree_side(
                &mut c[0],
                "arbol_izq",
                "Izquierda",
                &mut self.tree_l,
                &diffs,
                true,
                can_l,
                can_r,
                &spec_l_label,
                &mut self.tree_selected,
                &mut self.tree_anchor,
                &mut want_delete,
                #[cfg(test)]
                &mut self.dbg.rows,
            ) {
                self.manage_prompt = Some(p);
            }
            if let Some(p) = tree_side(
                &mut c[1],
                "arbol_der",
                "Derecha",
                &mut self.tree_r,
                &diffs,
                false,
                can_l,
                can_r,
                &spec_r_label,
                &mut self.tree_selected,
                &mut self.tree_anchor,
                &mut want_delete,
                #[cfg(test)]
                &mut self.dbg.rows,
            ) {
                self.manage_prompt = Some(p);
            }
        });
        
        // Restauramos las filas originales
        self.tree_l.rows = orig_l;
        self.tree_r.rows = orig_r;
        // Carga diferida: pide el contenido de las carpetas recién desplegadas.
        let ctx = ui.ctx().clone();
        self.ensure_tree_loaded(true, &ctx);
        self.ensure_tree_loaded(false, &ctx);
        // Abre el diálogo de borrado por lotes para la selección del árbol.
        if let Some(side) = want_delete {
            let mut rows: Vec<(PathBuf, bool, bool, bool)> = Vec::new();
            for rel in &self.tree_selected {
                let l = self.tree_l.rows.iter().find(|r| &r.rel == rel);
                let rr = self.tree_r.rows.iter().find(|r| &r.rel == rel);
                let is_dir = l.or(rr).map(|r| r.is_dir).unwrap_or(false);
                if l.is_some() || rr.is_some() {
                    rows.push((rel.clone(), is_dir, l.is_some(), rr.is_some()));
                }
            }
            if let Some(p) = DeletePrompt::from_rows(rows, writable_l, writable_r, side) {
                self.delete_prompt = Some(p);
            }
        }
    }
}

/// Rutas (archivos y carpetas) que tienen diferencias, según la última comparación.
/// `Entry::has_diff` ya marca tanto los archivos distintos como las carpetas que los contienen.
fn paths_with_diffs(entries: &[Entry]) -> HashSet<PathBuf> {
    entries
        .iter()
        .filter(|e| e.has_diff)
        .map(|e| e.rel.clone())
        .collect()
}

/// Un lado del listado: cabecera y árbol de carpetas que se pueden expandir y contraer.
/// Devuelve una operación de gestión si el usuario la solicitó.
fn tree_side(
    ui: &mut Ui,
    id: &str,
    title: &str,
    t: &mut SideTree,
    diffs: &HashSet<PathBuf>,
    left: bool,
    can_l: bool,
    can_r: bool,
    _label: &str,
    selected: &mut HashSet<PathBuf>,
    anchor: &mut Option<(bool, PathBuf)>,
    want_delete: &mut Option<Option<bool>>,
    #[cfg(test)]
    dbg_rows: &mut Vec<egui::Rect>,
) -> Option<ManagePrompt> {
    let (mut expand_all, mut collapse_all) = (false, false);
    Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong());
            if t.loading {
                ui.spinner();
            } else if !t.rows.is_empty() {
                ui.label(RichText::new(format!("{} elementos", t.rows.len())).weak());
                ui.separator();
                if ui.small_button("Expandir todo").clicked() {
                    expand_all = true;
                }
                if ui.small_button("Contraer todo").clicked() {
                    collapse_all = true;
                }
            }
        });
        if !t.label.is_empty() {
            ui.label(RichText::new(&t.label).weak().size(11.5));
        }
        if let Some(e) = &t.error {
            ui.label(RichText::new(e).color(ORANGE).size(12.5));
        } else if t.rows.is_empty() && !t.loading {
            ui.label(RichText::new("Elige una carpeta para ver su contenido.").weak());
        }
    });
    if expand_all {
        t.expand_all = true;
        t.expanded.extend(t.rows.iter().filter(|r| r.is_dir).map(|r| r.rel.clone()));
    }
    if collapse_all {
        t.expand_all = false;
        t.expanded.clear();
    }

    // Filas visibles: las de una carpeta contraída se ocultan.
    let visible: Vec<usize> = {
        let mut v = Vec::new();
        let mut hide_below: Option<usize> = None;
        for (i, r) in t.rows.iter().enumerate() {
            if let Some(d) = hide_below {
                if r.depth > d {
                    continue;
                }
                hide_below = None;
            }
            v.push(i);
            if r.is_dir && !t.expanded.contains(&r.rel) {
                hide_below = Some(r.depth);
            }
        }
        v
    };

    let mut toggle: Option<PathBuf> = None;
    let mut menu_manage: Option<(usize, ManageAct)> = None;
    let scroll_offset = t.scroll_to.as_ref().and_then(|rel| {
        visible
            .iter()
            .position(|&i| t.rows[i].rel == *rel)
            .map(|row| (row as f32 * TREE_ROW_H - ui.available_height() / 2.0).max(0.0))
    });
    if scroll_offset.is_some() {
        // Solo se consuma cuando la fila ya está cargada y visible.
        t.scroll_to = None;
    }
    ui.push_id(id, |ui| {
        let fg = ui.visuals().text_color();
        let dim = ui.visuals().weak_text_color();
        let font = FontId::proportional(13.5);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false]);
            if let Some(off) = scroll_offset {
                area = area.vertical_scroll_offset(off);
            }
            area.show_rows(ui, TREE_ROW_H, visible.len(), |ui, range| {
                    for &i in &visible[range] {
                        let r = &t.rows[i];
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), TREE_ROW_H), Sense::click_and_drag());
                        #[cfg(test)]
                        dbg_rows.push(rect);
                        let p = ui.painter().clone();
                        let name = r.rel.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        // Resaltado de carpetas (y archivos) con diferencias.
                        let dark = ui.visuals().dark_mode;
                        let has_diff = diffs.contains(&r.rel);
                        if has_diff {
                            p.rect_filled(rect, 0.0, status_color(Status::Different, dark));
                        }
                        if resp.hovered() {
                            p.rect_filled(rect, 0.0, egui::Color32::from_rgba_unmultiplied(128, 128, 128, 24));
                        }
                        if selected.contains(&r.rel) {
                            let sel = ui.visuals().selection;
                            p.rect_filled(rect, 0.0, sel.bg_fill.gamma_multiply(0.45));
                            p.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, sel.stroke.color));
                        }
                        let meta = Meta { size: r.size, modified: r.modified, mode: None };
                        let open = t.expanded.contains(&r.rel);
                        let name_fg = if has_diff { status_text(Status::Different, dark) } else { fg };
                        paint_side(&p, rect, &name, r.depth, r.is_dir, open, &meta, false, has_diff, name_fg, dim, &font);
                        // ¿El clic fue sobre el triángulo de despliegue?
                        let on_tri = |side: egui::Rect| -> bool {
                            let c = egui::pos2(
                                side.left() + 16.0 + r.depth as f32 * 16.0 + 4.0,
                                side.center().y,
                            );
                            ui.input(|inp| inp.pointer.interact_pos())
                                .is_some_and(|pp| {
                                    egui::Rect::from_center_size(c, vec2(18.0, TREE_ROW_H))
                                        .contains(pp)
                                })
                        };
                        if resp.clicked() {
                            let cmd = ui.input(|i| i.modifiers.command);
                            let shift = ui.input(|i| i.modifiers.shift);
                            if r.is_dir && on_tri(rect) {
                                toggle = Some(r.rel.clone());
                            } else if shift {
                                let ai = anchor
                                    .as_ref()
                                    .filter(|(l, _)| *l == left)
                                    .and_then(|(_, arel)| {
                                        visible.iter().position(|&vi| &t.rows[vi].rel == arel)
                                    });
                                match ai.and_then(|ai| {
                                    visible.iter().position(|&vi| vi == i).map(|ci| (ai, ci))
                                }) {
                                    Some((ai, ci)) => {
                                        let (lo, hi) = (ai.min(ci), ai.max(ci));
                                        selected.clear();
                                        for &vi in &visible[lo..=hi] {
                                            selected.insert(t.rows[vi].rel.clone());
                                        }
                                        *anchor = Some((left, r.rel.clone()));
                                    }
                                    None => {
                                        selected.clear();
                                        selected.insert(r.rel.clone());
                                        *anchor = Some((left, r.rel.clone()));
                                    }
                                }
                            } else if cmd {
                                if !selected.remove(&r.rel) {
                                    selected.insert(r.rel.clone());
                                }
                                *anchor = Some((left, r.rel.clone()));
                            } else {
                                selected.clear();
                                selected.insert(r.rel.clone());
                                *anchor = Some((left, r.rel.clone()));
                            }
                        }
                        if r.is_dir && resp.double_clicked() {
                            toggle = Some(r.rel.clone());
                        }
                        // Clic derecho: menú contextual exclusivo del lado clicado
                        let is_left = left;
                        resp.context_menu(|ui| {
                            // El menú actúa sobre la fila pulsada si no estaba seleccionada.
                            if !selected.contains(&r.rel) {
                                selected.clear();
                                selected.insert(r.rel.clone());
                                *anchor = Some((left, r.rel.clone()));
                            }
                            if is_left {
                                if ui.add_enabled(can_l, egui::Button::new("Nueva carpeta…")).clicked() {
                                    menu_manage = Some((i, ManageAct::NewDir));
                                    ui.close_menu();
                                }
                                if ui.add_enabled(can_l, egui::Button::new("Nuevo archivo…")).clicked() {
                                    menu_manage = Some((i, ManageAct::NewFile));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.add_enabled(can_l, egui::Button::new("Renombrar…")).clicked() {
                                    menu_manage = Some((i, ManageAct::Rename));
                                    ui.close_menu();
                                }
                                if selected.len() > 1 {
                                    if ui
                                        .add_enabled(
                                            can_l,
                                            egui::Button::new(format!(
                                                "Borrar selección… ({} elementos)",
                                                selected.len()
                                            )),
                                        )
                                        .clicked()
                                    {
                                        *want_delete = Some(Some(true));
                                        ui.close_menu();
                                    }
                                    if ui
                                        .add_enabled(can_l, egui::Button::new("Borrar solo este…"))
                                        .clicked()
                                    {
                                        menu_manage = Some((i, ManageAct::Delete));
                                        ui.close_menu();
                                    }
                                } else if ui
                                    .add_enabled(can_l, egui::Button::new("Borrar…"))
                                    .clicked()
                                {
                                    menu_manage = Some((i, ManageAct::Delete));
                                    ui.close_menu();
                                }
                            } else {
                                if ui.add_enabled(can_r, egui::Button::new("Nueva carpeta…")).clicked() {
                                    menu_manage = Some((i, ManageAct::NewDir));
                                    ui.close_menu();
                                }
                                if ui.add_enabled(can_r, egui::Button::new("Nuevo archivo…")).clicked() {
                                    menu_manage = Some((i, ManageAct::NewFile));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.add_enabled(can_r, egui::Button::new("Renombrar…")).clicked() {
                                    menu_manage = Some((i, ManageAct::Rename));
                                    ui.close_menu();
                                }
                                if selected.len() > 1 {
                                    if ui
                                        .add_enabled(
                                            can_r,
                                            egui::Button::new(format!(
                                                "Borrar selección… ({} elementos)",
                                                selected.len()
                                            )),
                                        )
                                        .clicked()
                                    {
                                        *want_delete = Some(Some(false));
                                        ui.close_menu();
                                    }
                                    if ui
                                        .add_enabled(can_r, egui::Button::new("Borrar solo este…"))
                                        .clicked()
                                    {
                                        menu_manage = Some((i, ManageAct::Delete));
                                        ui.close_menu();
                                    }
                                } else if ui
                                    .add_enabled(can_r, egui::Button::new("Borrar…"))
                                    .clicked()
                                {
                                    menu_manage = Some((i, ManageAct::Delete));
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                });
        });
    });
    if let Some(rel) = toggle {
        if !t.expanded.remove(&rel) {
            t.expanded.insert(rel);
        } else {
            // Al contraer manualmente se abandona «Expandir todo».
            t.expand_all = false;
        }
    }
    if let Some((i, act)) = menu_manage {
        if let Some(r) = t.rows.get(i) {
            let (rel, is_dir, name) = match act {
                ManageAct::NewDir | ManageAct::NewFile => {
                    let parent = if r.is_dir {
                        r.rel.clone()
                    } else {
                        r.rel.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                    };
                    (parent, act == ManageAct::NewDir, String::new())
                }
                ManageAct::Rename => (
                    r.rel.clone(),
                    r.is_dir,
                    r.rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                ),
                ManageAct::Delete => (r.rel.clone(), r.is_dir, String::new()),
            };
            return Some(ManagePrompt {
                left,
                act,
                rel,
                name,
                is_dir,
                error: None,
                focus: true,
            });
        }
    }
    None
}
