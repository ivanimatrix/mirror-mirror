//! Listado inmediato de la estructura de cada carpeta.
//!
//! En cuanto se elige una carpeta (a la izquierda o a la derecha) se muestra su contenido
//! en el panel, sin esperar a pulsar «Comparar».

use crate::icons::{paint_icon, Icon};
use crate::remote;
use crate::scan::{Entry, Meta, Status};
use crate::{
    paint_side, side_matches, status_text, App, DeletePrompt, DiffSide, ManageAct,
    ManagePrompt, PropertiesDialog, warn_color,
};
use eframe::egui::{
    self, vec2, Align, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, Ui,
};
use ignore::gitignore::Gitignore;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::SystemTime;

const TREE_ROW_H: f32 = 27.0;
const TREE_INDENT: f32 = 16.0;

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

/// Información compacta que se muestra en la cabecera de cada panel del árbol.
pub(crate) struct TreePaneInfo {
    pub protocol: &'static str,
    pub path: String,
    pub branch: Option<String>,
    pub dirty: usize,
}

/// Acciones que el menú contextual del árbol puede pedir a la aplicación.
#[derive(Default)]
struct TreeActions {
    manage: Option<ManagePrompt>,
    /// Copiar desde este lado al contrario (`true` = de izquierda a derecha).
    copy: Option<bool>,
    /// Abrir la diferencia de esta ruta en una pestaña.
    diff: Option<PathBuf>,
    /// Mostrar propiedades de `(lado, ruta)`.
    properties: Option<(bool, PathBuf)>,
    /// Abrir la ventana de sincronización.
    sync: bool,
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
    /// Datos de cabecera de un panel: protocolo, ruta, rama y cambios sin confirmar.
    pub(crate) fn tree_pane_info(&self, left: bool) -> TreePaneInfo {
        let (spec, cfg, tree, git) = if left {
            (&self.spec_l, &self.cfg_l, &self.tree_l, &self.git_l)
        } else {
            (&self.spec_r, &self.cfg_r, &self.tree_r, &self.git_r)
        };
        // En modo árbol el panel refleja la carpeta del formulario (recién
        // listada), no los orígenes de la comparación anterior, que aún se
        // puede consultar con «Ver la comparación anterior».
        let listed = if self.tree_mode { cfg.to_spec().ok() } else { None };
        let spec = listed.as_ref().or(spec.as_ref());
        let (protocol, mut path, mut branch) = match spec {
            Some(remote::Spec::Local(p)) => ("LOCAL", p.display().to_string(), None),
            Some(remote::Spec::Git { dir, branch }) => {
                ("GIT", dir.display().to_string(), Some(branch.clone()))
            }
            Some(remote::Spec::Sftp(c)) => (
                "SFTP",
                format!("{}@{}:{}  ·  {}", c.user, c.host, c.port, c.remote_path),
                None,
            ),
            Some(remote::Spec::Ftp(c)) => (
                "FTP",
                format!("{}@{}:{}  ·  {}", c.user, c.host, c.port, c.remote_path),
                None,
            ),
            None => match cfg.kind {
                crate::SrcKind::Local => ("LOCAL", cfg.path.clone(), None),
                crate::SrcKind::Sftp => (
                    "SFTP",
                    format!("{}@{}:{}", cfg.user, cfg.host, cfg.port),
                    None,
                ),
                crate::SrcKind::Ftp => (
                    "FTP",
                    format!("{}@{}:{}", cfg.user, cfg.host, cfg.port),
                    None,
                ),
            },
        };
        if path.trim().is_empty() {
            path = tree.label.clone();
        }
        if branch.is_none() {
            if let Some(g) = git.as_ref() {
                branch = Some(g.snapshot.clone().unwrap_or_else(|| g.head.clone()));
            }
        }
        let dirty = git.as_ref().map(|g| g.dirty.len()).unwrap_or(0);
        TreePaneInfo {
            protocol,
            path,
            branch,
            dirty,
        }
    }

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
        self.tree_from_listing = true;
        self.tree_filter.clear();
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
        self.tree_from_listing = false;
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
        if !self.entries.is_empty() && self.tree_mode && self.tree_from_listing {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Cambiaste una carpeta: se muestra su contenido. Pulsa «Comparar» para compararlas.")
                        .color(warn_color(ui.visuals().dark_mode))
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

        // Barra de acciones del árbol: filtro, .gitignore, expandir/contraer y comparar.
        // En modo árbol se prioriza la carpeta del formulario (lo que se está
        // listando), con la de la comparación como respaldo.
        let writable_l = if self.tree_mode {
            self.cfg_l
                .to_spec()
                .ok()
                .map(|s| s.writable())
                .or_else(|| self.spec_l.as_ref().map(|s| s.writable()))
                .unwrap_or(false)
        } else {
            self.spec_l
                .as_ref()
                .map(|s| s.writable())
                .or_else(|| self.cfg_l.to_spec().ok().map(|s| s.writable()))
                .unwrap_or(false)
        };
        let writable_r = if self.tree_mode {
            self.cfg_r
                .to_spec()
                .ok()
                .map(|s| s.writable())
                .or_else(|| self.spec_r.as_ref().map(|s| s.writable()))
                .unwrap_or(false)
        } else {
            self.spec_r
                .as_ref()
                .map(|s| s.writable())
                .or_else(|| self.cfg_r.to_spec().ok().map(|s| s.writable()))
                .unwrap_or(false)
        };
        let mut want_delete: Option<Option<bool>> = None;
        let mut clear_sel = false;
        let mut sel_all = false;
        let mut expand_all = false;
        let mut collapse_all = false;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("selecciona una carpeta a cada lado y compara cuando quieras")
                    .weak()
                    .size(11.5),
            );
            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.tree_filter)
                    .desired_width(250.0)
                    .hint_text("Filtrar lo listado…"),
            )
            .on_hover_text(
                "Filtra las filas ya cargadas. Ctrl+F abre el buscador de carpetas y archivos.",
            );
            if !self.tree_filter.is_empty()
                && ui.small_button("×").on_hover_text("Quitar filtro").clicked()
            {
                self.tree_filter.clear();
            }
            // Opción de comparación: solo cuando ya hay una comparación generada.
            if !self.entries.is_empty() {
                ui.add_enabled(
                    !self.entries.is_empty(),
                    egui::Checkbox::new(&mut self.tree_only_diff, "Solo diferencias"),
                )
                .on_hover_text("Oculta las filas idénticas: deja solo lo que cambia entre lados");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has_rows = !self.tree_l.rows.is_empty() || !self.tree_r.rows.is_empty();
                if ui
                    .add_enabled(has_rows, egui::Button::new("Contraer"))
                    .on_hover_text("Contrae todas las carpetas de ambos lados")
                    .clicked()
                {
                    collapse_all = true;
                }
                if ui
                    .add_enabled(has_rows, egui::Button::new("Expandir"))
                    .on_hover_text("Expande todas las carpetas de ambos lados (carga diferida)")
                    .clicked()
                {
                    expand_all = true;
                }
            });
        });

        if expand_all {
            for t in [&mut self.tree_l, &mut self.tree_r] {
                t.expand_all = true;
                t.expanded
                    .extend(t.rows.iter().filter(|r| r.is_dir).map(|r| r.rel.clone()));
            }
        }
        if collapse_all {
            for t in [&mut self.tree_l, &mut self.tree_r] {
                t.expand_all = false;
                t.expanded.clear();
            }
        }

        // Segunda fila: creación y selección. Se mantienen todas las acciones
        // que ya existían, pero separadas del filtro y de la navegación.
        let mut actions_diff_btn: Option<PathBuf> = None;
        let mut pending_diff: Option<PathBuf> = None;
        ui.horizontal_wrapped(|ui| {
            let mut root_manage: Option<ManagePrompt> = None;
            ui.menu_button("Nuevo", |ui| {
                if ui
                    .add_enabled(writable_l, egui::Button::new("Carpeta en la izquierda…"))
                    .clicked()
                {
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
                if ui
                    .add_enabled(writable_r, egui::Button::new("Carpeta en la derecha…"))
                    .clicked()
                {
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
                if ui
                    .add_enabled(writable_l, egui::Button::new("Archivo en la izquierda…"))
                    .clicked()
                {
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
                if ui
                    .add_enabled(writable_r, egui::Button::new("Archivo en la derecha…"))
                    .clicked()
                {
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
            let single_both = self.tree_selected.len() == 1
                && self.tree_selected.iter().next().is_some_and(|rel| {
                    self.entries
                        .iter()
                        .any(|e| &e.rel == rel && e.left.is_some() && e.right.is_some())
                });
            if ui
                .add_enabled(single_both, egui::Button::new("Ver diferencias"))
                .on_hover_text("Abre la comparación del elemento seleccionado (también Enter o doble clic)")
                .clicked()
            {
                if let Some(rel) = self.tree_selected.iter().next().cloned() {
                    actions_diff_btn = Some(rel);
                }
            }
        });
        if let Some(rel) = actions_diff_btn {
            pending_diff = Some(rel);
        }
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
            RichText::new(
                "Clic: seleccionar y enlazar el otro panel · Doble clic: diferencias · Enter: ver diferencias · Ctrl+clic: varios · Mayús+clic: rango · Clic derecho: acciones · Supr: borrar",
            )
            .weak()
            .size(11.5),
        );

        let entries = &self.entries;
        let diffs = paths_with_diffs(entries);
        let statuses: HashMap<PathBuf, Status> = entries
            .iter()
            .map(|e| (e.rel.clone(), e.status))
            .collect();
        let can_l = writable_l;
        let can_r = writable_r;
        let info_l = self.tree_pane_info(true);
        let info_r = self.tree_pane_info(false);
        let filter = self.tree_filter.clone();
        // Sin comparación previa no hay diferencias que filtrar.
        let only_diff = self.tree_only_diff && !entries.is_empty();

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

        // Aplica filtro .gitignore antes de mostrar.
        let filtered_l = filter_gitignored(
            &rows_l,
            self.tree_l.gitignore.as_ref(),
            self.tree_l.hide_gitignored,
        );
        let filtered_r = filter_gitignored(
            &rows_r,
            self.tree_r.gitignore.as_ref(),
            self.tree_r.hide_gitignored,
        );

        // Guardamos las filas filtradas temporalmente para el árbol.
        let orig_l = std::mem::replace(&mut self.tree_l.rows, filtered_l);
        let orig_r = std::mem::replace(&mut self.tree_r.rows, filtered_r);

        let mut actions = TreeActions::default();
        if let Some(rel) = pending_diff {
            actions.diff = Some(rel);
        }
        // Enter: abre la diferencia del único elemento seleccionado (como en la tabla).
        if !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && self.tree_selected.len() == 1
        {
            if let Some(rel) = self.tree_selected.iter().next().cloned() {
                if entries
                    .iter()
                    .any(|e| e.rel == rel && e.left.is_some() && e.right.is_some())
                {
                    actions.diff = Some(rel);
                }
            }
        }
        // Enlace entre paneles: cada lado pide desplazar al contraparte.
        let mut link_right: Option<PathBuf> = None;
        let mut link_left: Option<PathBuf> = None;
        ui.columns(2, |c| {
            tree_side(
                &mut c[0],
                "arbol_izq",
                "IZQ",
                &mut self.tree_l,
                &diffs,
                &statuses,
                entries,
                true,
                can_l,
                can_r,
                &info_l,
                &filter,
                &mut self.tree_selected,
                &mut self.tree_anchor,
                &mut want_delete,
                &mut actions,
                only_diff,
                &mut link_right,
                #[cfg(test)]
                &mut self.dbg.rows,
            );
            tree_side(
                &mut c[1],
                "arbol_der",
                "DER",
                &mut self.tree_r,
                &diffs,
                &statuses,
                entries,
                false,
                can_l,
                can_r,
                &info_r,
                &filter,
                &mut self.tree_selected,
                &mut self.tree_anchor,
                &mut want_delete,
                &mut actions,
                only_diff,
                &mut link_left,
                #[cfg(test)]
                &mut self.dbg.rows,
            );
        });
        // Desplaza y abre el camino del contraparte para que la fila quede a la vista.
        for (rel, tree) in [
            (link_right, &mut self.tree_r),
            (link_left, &mut self.tree_l),
        ] {
            if let Some(rel) = rel {
                let mut parent = rel.parent();
                while let Some(p) = parent {
                    if p.as_os_str().is_empty() {
                        break;
                    }
                    tree.expanded.insert(p.to_path_buf());
                    parent = p.parent();
                }
                tree.scroll_to = Some(rel);
            }
        }

        // Restauramos las filas originales.
        self.tree_l.rows = orig_l;
        self.tree_r.rows = orig_r;
        // Carga diferida: pide el contenido de las carpetas recién desplegadas.
        let ctx = ui.ctx().clone();
        self.ensure_tree_loaded(true, &ctx);
        self.ensure_tree_loaded(false, &ctx);

        // Acciones pedidas desde el menú contextual del árbol.
        if let Some(p) = actions.manage {
            self.manage_prompt = Some(p);
        }
        if let Some(from_left) = actions.copy {
            if self.busy() {
                self.msg = "Hay una operación en curso".into();
            } else {
                let idxs: BTreeSet<usize> = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| {
                        self.tree_selected.contains(&e.rel)
                            && if from_left {
                                e.left.is_some()
                            } else {
                                e.right.is_some()
                            }
                    })
                    .map(|(i, _)| i)
                    .collect();
                if idxs.is_empty() {
                    self.msg = "Selecciona algún elemento comparado para copiarlo".into();
                } else {
                    self.selected = idxs;
                    self.last_clicked = None;
                    self.request_copy(from_left, false);
                }
            }
        }
        if let Some(rel) = actions.diff {
            if let Some(i) = self
                .entries
                .iter()
                .position(|e| e.rel == rel && e.left.is_some() && e.right.is_some())
            {
                let ctx = ui.ctx().clone();
                self.open_entry_tab(i, &ctx);
            }
        }
        if let Some((left, rel)) = actions.properties {
            let props = {
                let spec = if left { &self.spec_l } else { &self.spec_r };
                self.entries
                    .iter()
                    .find(|e| e.rel == rel)
                    .map(|e| PropertiesDialog::new(left, e, spec, &self.entries))
            };
            if let Some(p) = props {
                self.properties = Some(p);
            }
        }
        if actions.sync {
            self.open_sync();
        }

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

/// Un lado del listado: cabecera, filtro local y filas del árbol.
#[allow(clippy::too_many_arguments)]
fn tree_side(
    ui: &mut Ui,
    id: &str,
    title: &str,
    t: &mut SideTree,
    diffs: &HashSet<PathBuf>,
    statuses: &HashMap<PathBuf, Status>,
    entries: &[Entry],
    left: bool,
    can_l: bool,
    can_r: bool,
    info: &TreePaneInfo,
    filter: &str,
    selected: &mut HashSet<PathBuf>,
    anchor: &mut Option<(bool, PathBuf)>,
    want_delete: &mut Option<Option<bool>>,
    actions: &mut TreeActions,
    only_diff: bool,
    link: &mut Option<PathBuf>,
    #[cfg(test)]
    dbg_rows: &mut Vec<egui::Rect>,
) {
    let dark = ui.visuals().dark_mode;
    // Búsqueda por ruta de la entrada comparada, sin recorrer `entries` por fila.
    let by_rel: HashMap<&Path, &Entry> =
        entries.iter().map(|e| (e.rel.as_path(), e)).collect();
    let query = filter.trim().to_lowercase();
    let text_filter = !query.is_empty();
    let filtering = text_filter || only_diff;

    // Coincidencias y ancestros que hay que mantener visibles al filtrar.
    let mut matches: HashSet<PathBuf> = HashSet::new();
    let mut ancestors: HashSet<PathBuf> = HashSet::new();
    if filtering {
        for r in &t.rows {
            let name = r
                .rel
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let full = r.rel.to_string_lossy().to_lowercase();
            let text_ok = !text_filter || name.contains(&query) || full.contains(&query);
            let diff_ok = !only_diff
                || diffs.contains(&r.rel)
                || statuses.get(&r.rel).is_some_and(|s| *s != Status::Same);
            if text_ok && diff_ok {
                matches.insert(r.rel.clone());
                let mut parent = r.rel.parent();
                while let Some(p) = parent {
                    if p.as_os_str().is_empty() {
                        break;
                    }
                    ancestors.insert(p.to_path_buf());
                    parent = p.parent();
                }
            }
        }
    }

    // Filas visibles: se ocultan las de una carpeta contraída; al filtrar,
    // los ancestros de una coincidencia se abren sin cambiar el estado real.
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
            if filtering && !matches.contains(&r.rel) && !ancestors.contains(&r.rel) {
                continue;
            }
            v.push(i);
            let open = t.expanded.contains(&r.rel) || ancestors.contains(&r.rel);
            if r.is_dir && !open {
                hide_below = Some(r.depth);
            }
        }
        v
    };

    // Cabecera compacta del panel: lado, protocolo, ruta, rama y recuento.
    let tag_col = match info.protocol {
        "LOCAL" => status_text(Status::RightOnly, dark),
        "SFTP" => status_text(Status::LeftOnly, dark),
        "GIT" => status_text(Status::MetaOnly, dark),
        _ => status_text(Status::Different, dark),
    };
    Frame::none()
        .fill(ui.visuals().widgets.noninteractive.bg_fill)
        .stroke(Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .rounding(4.0)
        .inner_margin(Margin::symmetric(10.0, 7.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .strong()
                        .size(9.5)
                        .color(ui.visuals().weak_text_color()),
                );
                Frame::none()
                    .stroke(Stroke::new(1.0_f32, tag_col))
                    .rounding(3.0)
                    .inner_margin(Margin::symmetric(5.0, 1.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(info.protocol)
                                .strong()
                                .size(9.0)
                                .color(tag_col),
                        );
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if t.loading {
                        ui.spinner();
                    } else {
                        ui.label(
                            RichText::new(format!("{} elementos", t.rows.len()))
                                .weak()
                                .size(10.0),
                        );
                    }
                    if filtering {
                        ui.label(
                            RichText::new(format!("{} coincidencias", matches.len()))
                                .color(tag_col)
                                .size(10.0),
                        );
                    }
                    if info.dirty > 0 {
                        ui.label(
                            RichText::new(format!("{} cambios", info.dirty))
                                .color(warn_color(ui.visuals().dark_mode))
                                .size(10.0),
                        );
                    }
                    if let Some(branch) = &info.branch {
                        ui.label(
                            RichText::new(format!("rama {branch}"))
                                .weak()
                                .size(10.0),
                        );
                    }
                    if t.gitignore.is_some() {
                        ui.checkbox(
                            &mut t.hide_gitignored,
                            RichText::new(".gitignore").size(10.0),
                        )
                        .on_hover_text(
                            "Oculta las rutas de este lado que figuran en su .gitignore",
                        );
                    }
                });
            });
            let path = if info.path.is_empty() {
                t.label.as_str()
            } else {
                info.path.as_str()
            };
            ui.add(
                egui::Label::new(
                    RichText::new(path)
                        .monospace()
                        .size(10.0)
                        .color(ui.visuals().weak_text_color()),
                )
                .truncate(),
            );
            if let Some(e) = &t.error {
                ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)).size(11.0));
            }
        });

    let mut toggle: Option<PathBuf> = None;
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

    ui.add_space(2.0);
    if visible.is_empty() {
        if t.error.is_none() {
            ui.add_space(8.0);
            let text = if filtering {
                "Sin coincidencias en lo listado."
            } else if t.loading {
                "Listando…"
            } else {
                "Elige una carpeta para ver su contenido."
            };
            ui.label(RichText::new(text).weak().size(11.5));
        }
        return;
    }

    ui.push_id(id, |ui| {
        let fg = ui.visuals().text_color();
        let dim = ui.visuals().weak_text_color();
        let font = FontId::proportional(13.0);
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
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), TREE_ROW_H),
                        Sense::click_and_drag(),
                    );
                    #[cfg(test)]
                    dbg_rows.push(rect);
                    let resp = resp.on_hover_text(r.rel.display().to_string());
                    let p = ui.painter().clone();
                    let name = r
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let has_diff = diffs.contains(&r.rel);
                    let st = statuses.get(&r.rel).copied();
                    // Sin tinte de fila: el color del estado va en el nombre y en el glifo.
                    if resp.hovered() {
                        p.rect_filled(
                            rect,
                            0.0,
                            egui::Color32::from_rgba_unmultiplied(128, 128, 128, if dark { 22 } else { 30 }),
                        );
                    }
                    if selected.contains(&r.rel) {
                        let sel = ui.visuals().selection;
                        p.rect_filled(rect, 0.0, sel.bg_fill.gamma_multiply(0.38));
                        p.rect_filled(
                            egui::Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
                            0.0,
                            sel.stroke.color,
                        );
                    }
                    let meta = Meta {
                        size: r.size,
                        modified: r.modified,
                        mode: None,
                    };
                    let open = t.expanded.contains(&r.rel) || ancestors.contains(&r.rel);
                    let name_col = match st {
                        Some(s) if s != Status::Same => status_text(s, dark),
                        _ if has_diff => status_text(Status::Different, dark),
                        _ => fg,
                    };
                    paint_side(
                        &p, rect, &name, r.depth, r.is_dir, open, &meta, false, has_diff, fg, dim,
                        &font, name_col,
                    );
                    // Las carpetas no tienen un tamaño propio: el hueco de la
                    // columna de tamaño se marca con una raya, como en el mockup.
                    if r.is_dir {
                        p.text(
                            egui::pos2(rect.right() - 120.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            "—",
                            font.clone(),
                            dim,
                        );
                    }
                    // Galón de despliegue para las carpetas (el icono de carpeta
                    // también alterna, de modo que no se pierde el clic habitual).
                    if r.is_dir {
                        let x = rect.left() + 7.0 + r.depth as f32 * TREE_INDENT;
                        let y = rect.center().y;
                        let st = Stroke::new(
                            1.4_f32,
                            if has_diff {
                                status_text(Status::Different, dark)
                            } else {
                                dim
                            },
                        );
                        if open {
                            p.line_segment(
                                [egui::pos2(x - 3.5, y - 1.5), egui::pos2(x, y + 2.0)],
                                st,
                            );
                            p.line_segment(
                                [egui::pos2(x, y + 2.0), egui::pos2(x + 3.5, y - 1.5)],
                                st,
                            );
                        } else {
                            p.line_segment(
                                [egui::pos2(x - 1.5, y - 3.5), egui::pos2(x + 2.0, y)],
                                st,
                            );
                            p.line_segment(
                                [egui::pos2(x + 2.0, y), egui::pos2(x - 1.5, y + 3.5)],
                                st,
                            );
                        }
                    }
                    // Las carpetas sin diferencias no llevan glifo: el mockup deja
                    // el hueco limpio y reserva los estados para lo que cambia.
                    if let Some(st) = st.filter(|s| !r.is_dir || *s != Status::Same || has_diff) {
                        let glyph = match st {
                            Status::Same if has_diff => Icon::Neq,
                            Status::Same => Icon::Eq,
                            Status::Different => Icon::Neq,
                            Status::MetaOnly => Icon::Approx,
                            Status::EolOnly => Icon::Return,
                            Status::LeftOnly => Icon::TriL,
                            Status::RightOnly => Icon::TriR,
                        };
                        let col = name_col;
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.right() - 196.0, rect.center().y),
                            vec2(12.0, 12.0),
                        );
                        paint_icon(&p, icon_rect, glyph, col);
                    }

                    // ¿El clic fue sobre el galón o el icono de la carpeta?
                    let on_tri = |side: egui::Rect| -> bool {
                        let x0 = side.left() + 2.0 + r.depth as f32 * TREE_INDENT;
                        let x1 = side.left() + 28.0 + r.depth as f32 * TREE_INDENT;
                        ui.input(|inp| inp.pointer.interact_pos()).is_some_and(|pp| {
                            egui::Rect::from_min_max(
                                egui::pos2(x0, side.top()),
                                egui::pos2(x1, side.bottom()),
                            )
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
                            // Enlace: el otro panel debe mostrar esta misma ruta.
                            *link = Some(r.rel.clone());
                        }
                    }
                    if r.is_dir && resp.double_clicked() && !on_tri(rect) {
                        toggle = Some(r.rel.clone());
                    }

                    // Clic derecho: menú contextual del lado pulsado.
                    let entry = by_rel.get(r.rel.as_path()).copied();
                    let in_this = if left {
                        entry.and_then(|e| e.left.as_ref()).is_some()
                    } else {
                        entry.and_then(|e| e.right.as_ref()).is_some()
                    };
                    let both = entry
                        .map(|e| e.left.is_some() && e.right.is_some())
                        .unwrap_or(false);
                    let can_this = if left { can_l } else { can_r };
                    let can_other = if left { can_r } else { can_l };
                    // Doble clic en un archivo presente en ambos lados: ver diferencias.
                    if !r.is_dir && resp.double_clicked() && both {
                        actions.diff = Some(r.rel.clone());
                    }
                    resp.context_menu(|ui| {
                        // El menú actúa sobre la fila pulsada si no estaba seleccionada.
                        if !selected.contains(&r.rel) {
                            selected.clear();
                            selected.insert(r.rel.clone());
                            *anchor = Some((left, r.rel.clone()));
                        }
                        ui.label(
                            RichText::new(if left {
                                "LADO IZQUIERDO"
                            } else {
                                "LADO DERECHO"
                            })
                            .strong()
                            .size(9.0)
                            .color(ui.visuals().weak_text_color()),
                        );
                        ui.separator();
                        let copy_label = if left {
                            "Copiar a la derecha"
                        } else {
                            "Copiar a la izquierda"
                        };
                        if ui
                            .add_enabled(
                                can_other && in_this,
                                egui::Button::new(copy_label),
                            )
                            .clicked()
                        {
                            actions.copy = Some(left);
                            ui.close_menu();
                        }
                        if !r.is_dir
                            && ui
                                .add_enabled(both, egui::Button::new("Ver diferencias"))
                                .clicked()
                        {
                            actions.diff = Some(r.rel.clone());
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_this, egui::Button::new("Nueva carpeta…"))
                            .clicked()
                        {
                            let parent = if r.is_dir {
                                r.rel.clone()
                            } else {
                                r.rel.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                            };
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::NewDir,
                                rel: parent,
                                name: String::new(),
                                is_dir: true,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_this, egui::Button::new("Nuevo archivo…"))
                            .clicked()
                        {
                            let parent = if r.is_dir {
                                r.rel.clone()
                            } else {
                                r.rel.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                            };
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::NewFile,
                                rel: parent,
                                name: String::new(),
                                is_dir: false,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                can_this,
                                egui::Button::new("Renombrar…"),
                            )
                            .clicked()
                        {
                            let name = r
                                .rel
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::Rename,
                                rel: r.rel.clone(),
                                name,
                                is_dir: r.is_dir,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        if selected.len() > 1 {
                            if ui
                                .add_enabled(
                                    can_this,
                                    egui::Button::new(format!(
                                        "Borrar selección… ({} elementos)",
                                        selected.len()
                                    )),
                                )
                                .clicked()
                            {
                                *want_delete = Some(Some(left));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    can_this,
                                    egui::Button::new("Borrar solo este…"),
                                )
                                .clicked()
                            {
                                actions.manage = Some(ManagePrompt {
                                    left,
                                    act: ManageAct::Delete,
                                    rel: r.rel.clone(),
                                    name: String::new(),
                                    is_dir: r.is_dir,
                                    error: None,
                                    focus: true,
                                });
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(
                                can_this,
                                egui::Button::new("Borrar…"),
                            )
                            .clicked()
                        {
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::Delete,
                                rel: r.rel.clone(),
                                name: String::new(),
                                is_dir: r.is_dir,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(entry.is_some(), egui::Button::new("Propiedades…"))
                            .clicked()
                        {
                            actions.properties = Some((left, r.rel.clone()));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(
                                !entries.is_empty(),
                                egui::Button::new("Sincronización…"),
                            )
                            .clicked()
                        {
                            actions.sync = true;
                            ui.close_menu();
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
}
