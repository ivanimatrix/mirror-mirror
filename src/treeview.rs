//! Listado inmediato de la estructura de cada carpeta.
//!
//! En cuanto se elige una carpeta (a la izquierda o a la derecha) se muestra su contenido
//! en el panel, sin esperar a pulsar «Comparar».

use crate::scan::{Entry, Meta, Status};
use crate::{paint_side, status_color, status_text, App, DeletePrompt, ManageAct, ManagePrompt, ORANGE};
use eframe::egui::{self, vec2, FontId, Frame, RichText, Sense, Stroke, Ui};
use crate::remote;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::SystemTime;

const TREE_ROW_H: f32 = 22.0;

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
}

/// Resultado de un listado en segundo plano.
pub struct TreeMsg {
    pub left: bool,
    /// Se descarta si ya hay un listado más reciente de ese lado.
    pub gen: u64,
    pub res: Result<Vec<TreeRow>, String>,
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
        self.tree_mode = true;
        self.tree_selected.clear();
        self.tree_anchor = None;
        self.msg = "Listando carpeta…".into();

        let tx = self.tree_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<Vec<TreeRow>, String> {
                let cancel = Arc::new(AtomicBool::new(false));
                let mut fs = remote::connect(&spec)?;
                let listing = fs.list(&cancel)?;
                Ok(listing
                    .into_iter()
                    .map(|(rel, (is_dir, meta))| TreeRow {
                        depth: rel.components().count().saturating_sub(1),
                        rel,
                        is_dir,
                        size: meta.size,
                        modified: meta.modified,
                    })
                    .collect())
            };
            let _ = tx.send(TreeMsg { left, gen, res: run() });
            ctx.request_repaint();
        });
    }

    /// Recibe los listados que terminaron.
    pub fn poll_trees(&mut self) {
        while let Ok(msg) = self.tree_rx.try_recv() {
            let (current, tree) = if msg.left {
                (self.tree_gen_l, &mut self.tree_l)
            } else {
                (self.tree_gen_r, &mut self.tree_r)
            };
            if msg.gen != current {
                continue;
            }
            tree.loading = false;
            match msg.res {
                Ok(rows) => {
                    self.msg = format!("{} elementos listados", rows.len());
                    tree.rows = rows;
                    tree.error = None;
                }
                Err(e) => {
                    tree.rows.clear();
                    tree.error = Some(e);
                }
            }
            self.tree_mode = true;
        }
    }

    /// Tras una comparación, el listado de cada lado se deduce de sus resultados.
    pub fn fill_trees_from_entries(&mut self) {
        for left in [true, false] {
            let rows: Vec<TreeRow> = self
                .entries
                .iter()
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
            let tree = if left { &mut self.tree_l } else { &mut self.tree_r };
            tree.rows = rows;
            tree.label = label;
            tree.loading = false;
            tree.error = None;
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
        let mut want_delete = false;
        let mut clear_sel = false;
        ui.horizontal(|ui| {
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
                want_delete = true;
            }
            if ui
                .add_enabled(!self.tree_selected.is_empty(), egui::Button::new("Limpiar"))
                .clicked()
            {
                clear_sel = true;
            }
        });
        if clear_sel {
            self.tree_selected.clear();
            self.tree_anchor = None;
        }
        // Tecla Supr: borrar la selección del árbol.
        if !self.tree_selected.is_empty()
            && (writable_l || writable_r)
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            want_delete = true;
        }
        ui.add_space(2.0);
        ui.label(
            RichText::new("Clic: seleccionar · Ctrl+clic: varios · Mayús+clic: rango · Supr: borrar")
                .weak()
                .size(12.0),
        );

        let entries = &self.entries;
        let can_l = self.spec_l.as_ref().is_some_and(|s| s.writable());
        let can_r = self.spec_r.as_ref().is_some_and(|s| s.writable());
        let spec_l_label = self.spec_l.as_ref().map(|s| s.describe()).unwrap_or_default();
        let spec_r_label = self.spec_r.as_ref().map(|s| s.describe()).unwrap_or_default();
        ui.columns(2, |c| {
            if let Some(p) = tree_side(
                &mut c[0],
                "arbol_izq",
                "Izquierda",
                &mut self.tree_l,
                entries,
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
                entries,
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
        // Abre el diálogo de borrado por lotes para la selección del árbol.
        if want_delete {
            let mut rows: Vec<(PathBuf, bool, bool, bool)> = Vec::new();
            for rel in &self.tree_selected {
                let l = self.tree_l.rows.iter().find(|r| &r.rel == rel);
                let rr = self.tree_r.rows.iter().find(|r| &r.rel == rel);
                let is_dir = l.or(rr).map(|r| r.is_dir).unwrap_or(false);
                if l.is_some() || rr.is_some() {
                    rows.push((rel.clone(), is_dir, l.is_some(), rr.is_some()));
                }
            }
            if let Some(p) = DeletePrompt::from_rows(rows, writable_l, writable_r) {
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
    entries: &[Entry],
    left: bool,
    can_l: bool,
    can_r: bool,
    _label: &str,
    selected: &mut HashSet<PathBuf>,
    anchor: &mut Option<(bool, PathBuf)>,
    want_delete: &mut bool,
    #[cfg(test)]
    dbg_rows: &mut Vec<egui::Rect>,
) -> Option<ManagePrompt> {
    let (mut expand_all, mut collapse_all) = (false, false);
    // Carpetas (y archivos) con diferencias: se resaltan en el listado.
    let diffs = paths_with_diffs(entries);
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
        t.expanded = t.rows.iter().filter(|r| r.is_dir).map(|r| r.rel.clone()).collect();
    }
    if collapse_all {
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
    ui.push_id(id, |ui| {
        let fg = ui.visuals().text_color();
        let dim = ui.visuals().weak_text_color();
        let font = FontId::proportional(13.5);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false])
                .show_rows(ui, TREE_ROW_H, visible.len(), |ui, range| {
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
                                if ui.add_enabled(can_l, egui::Button::new("Borrar…")).clicked() {
                                    menu_manage = Some((i, ManageAct::Delete));
                                    ui.close_menu();
                                }
                                if selected.len() > 1
                                    && ui
                                        .add_enabled(
                                            can_l || can_r,
                                            egui::Button::new(format!(
                                                "Borrar selección… ({} elementos)",
                                                selected.len()
                                            )),
                                        )
                                        .clicked()
                                {
                                    *want_delete = true;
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
                                if ui.add_enabled(can_r, egui::Button::new("Borrar…")).clicked() {
                                    menu_manage = Some((i, ManageAct::Delete));
                                    ui.close_menu();
                                }
                                if selected.len() > 1
                                    && ui
                                        .add_enabled(
                                            can_l || can_r,
                                            egui::Button::new(format!(
                                                "Borrar selección… ({} elementos)",
                                                selected.len()
                                            )),
                                        )
                                        .clicked()
                                {
                                    *want_delete = true;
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
