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

impl App {
    pub(crate) fn folders_view(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.dbg.rows.clear();
            self.dbg.toolbar_delete = None;
            self.dbg.context_delete = None;
            self.dbg.search_button = None;
        }
        // Sin comparación todavía, o el usuario acaba de elegir/listar una
        // carpeta (modo árbol): se muestra el listado de cada lado.
        if self.entries.is_empty() || self.tree_mode {
            self.tree_panes(ui);
            return;
        }

        let remote_l = self
            .spec_l
            .as_ref()
            .filter(|s| s.is_remote())
            .map(|s| s.describe());
        let remote_r = self
            .spec_r
            .as_ref()
            .filter(|s| s.is_remote())
            .map(|s| s.describe());
        let can_l = self.spec_l.as_ref().is_some_and(|s| s.writable());
        let can_r = self.spec_r.as_ref().is_some_and(|s| s.writable());
        // Cabeceras por panel: lado, protocolo, ruta, cambios y recuento,
        // con el .gitignore de cada lado, como en la propuesta minimalista.
        let info_l = self.tree_pane_info(true);
        let info_r = self.tree_pane_info(false);
        let n_l = self.entries.iter().filter(|e| e.left.is_some()).count();
        let n_r = self.entries.iter().filter(|e| e.right.is_some()).count();
        ui.columns(2, |c| {
            for idx in 0..2 {
                let col = &mut c[idx];
                let left = idx == 0;
                let info = if left { &info_l } else { &info_r };
                let n = if left { n_l } else { n_r };
                let dk = col.visuals().dark_mode;
                let tag = match info.protocol {
                    "LOCAL" => status_text(Status::RightOnly, dk),
                    "SFTP" => status_text(Status::LeftOnly, dk),
                    "GIT" => status_text(Status::MetaOnly, dk),
                    _ => status_text(Status::Different, dk),
                };
                Frame::none()
                    .fill(col.visuals().widgets.noninteractive.bg_fill)
                    .rounding(0.0)
                    .inner_margin(Margin::symmetric(8.0, 4.0))
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if left { "IZQ" } else { "DER" })
                                    .strong()
                                    .size(9.5)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            ui.label(RichText::new(info.protocol).strong().size(9.0).color(tag));
                            ui.add(
                                egui::Label::new(RichText::new(&info.path).size(11.0).weak())
                                    .truncate(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let t = if left {
                                        &mut self.tree_l
                                    } else {
                                        &mut self.tree_r
                                    };
                                    if t.gitignore.is_some() {
                                        ui.checkbox(&mut t.hide_gitignored, ".gitignore")
                                            .on_hover_text(
                                                "Oculta lo que el .gitignore de este lado ignora",
                                            );
                                    }
                                    ui.label(RichText::new(format!("{n} elem.")).weak().size(10.5));
                                    if info.dirty > 0 {
                                        ui.label(
                                            RichText::new(format!("{} cambios", info.dirty))
                                                .color(warn_color(ui.visuals().dark_mode))
                                                .size(10.5),
                                        );
                                    }
                                },
                            );
                        });
                    });
            }
        });
        ui.add_space(2.0);
        if self.git_l.is_some() || self.git_r.is_some() || remote_l.is_some() || remote_r.is_some()
        {
            let mut clicked: Option<(bool, String)> = None;
            ui.columns(2, |c| {
                if let Some(b) = git_card(&mut c[0], "git_izq", &self.git_l, remote_l.as_deref()) {
                    clicked = Some((true, b));
                }
                if let Some(b) = git_card(&mut c[1], "git_der", &self.git_r, remote_r.as_deref()) {
                    clicked = Some((false, b));
                }
            });
            if let Some((left, b)) = clicked {
                if !self.busy() {
                    self.on_branch_click(left, b);
                }
            }
        }

        // Resumen: un solo recorrido para todos los contadores.
        let dark = ui.visuals().dark_mode;
        let (mut n_same, mut n_diff, mut n_meta, mut n_eol, mut n_left, mut n_right) =
            (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        for e in &self.entries {
            if e.is_dir || !side_matches(e, self.diff_side) {
                continue;
            }
            match e.status {
                Status::Same => n_same += 1,
                Status::Different => n_diff += 1,
                Status::MetaOnly => n_meta += 1,
                Status::EolOnly => n_eol += 1,
                Status::LeftOnly => n_left += 1,
                Status::RightOnly => n_right += 1,
            }
        }
        ui.horizontal(|ui| {
            chip(ui, &format!("{n_same} iguales"), ui.visuals().widgets.inactive.bg_fill, ui.visuals().text_color());
            chip(ui, &format!("{n_diff} diferentes"), status_color(Status::Different, dark), status_text(Status::Different, dark))
                .on_hover_text("El contenido es distinto");
            if n_meta > 0 {
                chip(ui, &format!("{n_meta} solo metadatos"), status_color(Status::MetaOnly, dark), status_text(Status::MetaOnly, dark))
                    .on_hover_text("Contenido idéntico; difieren la fecha de modificación o los permisos");
            }
            if n_eol > 0 {
                chip(ui, &format!("{n_eol} solo saltos de línea"), status_color(Status::EolOnly, dark), status_text(Status::EolOnly, dark))
                    .on_hover_text("El texto es igual; difieren los saltos de línea (LF, CRLF…)");
            }
            chip(ui, &format!("{n_left} solo a la izquierda"), status_color(Status::LeftOnly, dark), status_text(Status::LeftOnly, dark));
            chip(ui, &format!("{n_right} solo a la derecha"), status_color(Status::RightOnly, dark), status_text(Status::RightOnly, dark));
            ui.label(RichText::new("Clic: seleccionar · Ctrl+clic: varios · Mayús+clic: rango · Doble clic: diferencias · Clic derecho: copiar · Supr: borrar").weak().size(12.0));
        });
        ui.add_space(2.0);

        let busy = self.busy();
        let (
            mut want_copy,
            mut sel_diffs,
            mut sel_all,
            mut clear_sel,
            mut want_undo,
            mut want_search,
        ) = (None::<bool>, None::<DiffSide>, false, false, false, false);
        // Atajos de la vista de carpetas (la pestaña de archivos usa Ctrl+S para guardar).
        let no_text_focus = !ui.ctx().wants_keyboard_input();
        if no_text_focus && !busy && self.search_prompt.is_none() {
            let key_side = ui.input(|i| {
                if !i.modifiers.command || !i.key_pressed(egui::Key::D) {
                    return None;
                }
                if i.modifiers.shift {
                    Some(DiffSide::Left)
                } else if i.modifiers.alt {
                    Some(DiffSide::Right)
                } else {
                    Some(DiffSide::Both)
                }
            });
            if sel_diffs.is_none() {
                sel_diffs = key_side;
            }
            if ui.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S))
            {
                self.open_sync();
            }
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
                want_search = true;
            }
        }
        let mut want_delete: Option<Option<bool>> = None;
        let (mut expand_all, mut collapse_all) = (false, false);
        let mut root_manage: Option<(bool, ManageAct)> = None;
        let undo_tip = self
            .journal
            .last()
            .map(|r| {
                format!(
                    "Restaura «{}» ({}) a como estaba antes de guardar a las {}",
                    r.file.rel.display(),
                    if r.left { "izquierda" } else { "derecha" },
                    r.when
                )
            })
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} seleccionados", self.selected.len()));
            let any = !self.selected.is_empty() && !busy;
            if icon_button(ui, Icon::ArrowR, "Copiar selección", any)
                .on_hover_text("Copia lo seleccionado (archivos o carpetas) de izquierda a derecha")
                .clicked()
            {
                want_copy = Some(true);
            }
            if icon_button(ui, Icon::ArrowL, "Copiar selección", any)
                .on_hover_text("Copia lo seleccionado (archivos o carpetas) de derecha a izquierda")
                .clicked()
            {
                want_copy = Some(false);
            }
            let del_btn = ui
                .add_enabled(any && (can_l || can_r), egui::Button::new("Borrar selección…"))
                .on_hover_text("Borra de un lado o de ambos los archivos y carpetas seleccionados");
            #[cfg(test)]
            {
                self.dbg.toolbar_delete = Some(del_btn.rect);
            }
            if del_btn.clicked() {
                want_delete = Some(None);
            }
            ui.menu_button("Nuevo", |ui| {
                if ui.add_enabled(can_l, egui::Button::new("Carpeta en la izquierda…")).clicked() {
                    root_manage = Some((true, ManageAct::NewDir));
                    ui.close_menu();
                }
                if ui.add_enabled(can_r, egui::Button::new("Carpeta en la derecha…")).clicked() {
                    root_manage = Some((false, ManageAct::NewDir));
                    ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(can_l, egui::Button::new("Archivo en la izquierda…")).clicked() {
                    root_manage = Some((true, ManageAct::NewFile));
                    ui.close_menu();
                }
                if ui.add_enabled(can_r, egui::Button::new("Archivo en la derecha…")).clicked() {
                    root_manage = Some((false, ManageAct::NewFile));
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Crea una carpeta o un archivo en la raíz de un lado");
            let current_side = self.diff_side;
            ui.menu_button("Seleccionar diferencias", |ui| {
                if ui
                    .selectable_label(current_side == DiffSide::Both, "Ambos lados")
                    .on_hover_text("Comportamiento habitual: se muestran y seleccionan todas las diferencias (Ctrl+D)")
                    .clicked()
                {
                    sel_diffs = Some(DiffSide::Both);
                    ui.close_menu();
                }
                if ui
                    .selectable_label(current_side == DiffSide::Left, "Diferencias del lado izquierdo")
                    .on_hover_text("En el panel derecho solo se muestran las carpetas y archivos que también existen en el izquierdo (Ctrl+Mayús+D)")
                    .clicked()
                {
                    sel_diffs = Some(DiffSide::Left);
                    ui.close_menu();
                }
                if ui
                    .selectable_label(current_side == DiffSide::Right, "Diferencias del lado derecho")
                    .on_hover_text("En el panel izquierdo solo se muestran las carpetas y archivos que también existen en el derecho (Ctrl+Alt+D)")
                    .clicked()
                {
                    sel_diffs = Some(DiffSide::Right);
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Elige qué panel se usa como referencia para ocultar lo que no coincide (Ctrl+D)");
            if ui
                .button("Seleccionar todo")
                .on_hover_text("Selecciona todas las filas visibles (también Ctrl+A)")
                .clicked()
            {
                sel_all = true;
            }
            if ui.button("Limpiar").clicked() {
                clear_sel = true;
            }
            let search_btn = ui
                .button("Buscar…")
                .on_hover_text("Busca carpetas y archivos en ambos paneles (Ctrl+F)");
            #[cfg(test)]
            {
                self.dbg.search_button = Some(search_btn.rect);
            }
            if search_btn.clicked() {
                want_search = true;
            }
            ui.separator();
            if ui.button("Expandir todo").clicked() {
                expand_all = true;
            }
            if ui.button("Contraer todo").clicked() {
                collapse_all = true;
            }
            ui.separator();
            if ui
                .add_enabled(
                    !busy && !self.journal.is_empty(),
                    egui::Button::new(format!("Deshacer guardado ({})", self.journal.len())),
                )
                .on_hover_text(undo_tip)
                .clicked()
            {
                want_undo = true;
            }
        });
        if want_search {
            self.search_prompt = Some(SearchPrompt::new());
        }
        // Tecla Supr: borrar la selección (si no se está escribiendo en un campo).
        if !busy
            && !self.selected.is_empty()
            && (can_l || can_r)
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            want_delete = Some(None);
        }
        if let Some((left, act)) = root_manage {
            self.manage_prompt = Some(ManagePrompt {
                left,
                act,
                rel: PathBuf::new(),
                name: String::new(),
                is_dir: act == ManageAct::NewDir,
                error: None,
                focus: true,
            });
        }
        if let Some(side) = sel_diffs {
            self.diff_side = side;
            self.selected = {
                let gi_l = self.tree_l.gitignore.as_ref();
                let gi_r = self.tree_r.gitignore.as_ref();
                let hide_l = self.tree_l.hide_gitignored;
                let hide_r = self.tree_r.hide_gitignored;
                diff_indices(&self.entries, side, |e| {
                    crate::treeview::hidden_by_gitignore(e, gi_l, hide_l, gi_r, hide_r)
                })
            };
            // El árbol de carpetas cargadas se recalcula para mostrar la selección.
            self.refresh_tree_for_selection();
            self.last_clicked = None;
        }
        if clear_sel {
            self.selected.clear();
            self.last_clicked = None;
        }
        if expand_all {
            self.collapsed.clear();
        }
        if collapse_all {
            self.collapsed = self
                .entries
                .iter()
                .filter(|e| e.is_dir)
                .map(|e| e.rel.clone())
                .collect();
        }
        if let Some(from_left) = want_copy {
            self.request_copy(from_left, false);
        }
        if want_undo && !self.journal.is_empty() {
            let ctx = ui.ctx().clone();
            let last = self.journal.len() - 1;
            self.undo_save(last, &ctx);
        }
        ui.add_space(2.0);

        let want_delete = self.folders_rows(ui, busy, can_l, can_r, dark, sel_all, want_delete);
        if let Some(side) = want_delete {
            if let Some(p) =
                DeletePrompt::from_selection(&self.entries, &self.selected, can_l, can_r, side)
            {
                self.delete_prompt = Some(p);
            }
        }
    }
}

mod rows;
