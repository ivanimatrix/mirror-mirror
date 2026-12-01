//! Listado inmediato de la estructura de cada carpeta.
//!
//! En cuanto se elige una carpeta (a la izquierda o a la derecha) se muestra su contenido
//! en el panel, sin esperar a pulsar «Comparar».

use crate::scan::{Entry, Meta, Status};
use crate::{paint_side, status_color, status_text, App, ORANGE};
use eframe::egui::{self, vec2, FontId, Frame, RichText, Sense, Ui};
use crate::remote;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::SystemTime;

const TREE_ROW_H: f32 = 22.0;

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
        ui.columns(2, |c| {
            tree_side(&mut c[0], "arbol_izq", "Izquierda", &mut self.tree_l, &self.entries);
            tree_side(&mut c[1], "arbol_der", "Derecha", &mut self.tree_r, &self.entries);
        });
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
fn tree_side(ui: &mut Ui, id: &str, title: &str, t: &mut SideTree, entries: &[Entry]) {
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
                            ui.allocate_exact_size(vec2(ui.available_width(), TREE_ROW_H), Sense::click());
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
                        let meta = Meta { size: r.size, modified: r.modified, mode: None };
                        let open = t.expanded.contains(&r.rel);
                        let name_fg = if has_diff { status_text(Status::Different, dark) } else { fg };
                        paint_side(&p, rect, &name, r.depth, r.is_dir, open, &meta, false, name_fg, dim, &font);
                        if r.is_dir && resp.clicked() {
                            toggle = Some(r.rel.clone());
                        }
                    }
                });
        });
    });
    if let Some(rel) = toggle {
        if !t.expanded.remove(&rel) {
            t.expanded.insert(rel);
        }
    }
}
