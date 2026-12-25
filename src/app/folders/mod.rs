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
            self.dbg.path_l = None;
            self.dbg.path_r = None;
        }
        // Sin comparación todavía, o el usuario acaba de elegir/listar una
        // carpeta (modo árbol): se muestra el listado de cada lado.
        if self.entries.is_empty() || self.tree_mode {
            self.tree_panes(ui);
            return;
        }

        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        let density = crate::ui::DensityMetrics::from_mode(self.density_mode);
        let state_id = egui::Id::new("ide_folders_view_state");
        let mut vstate: FoldersViewState =
            ui.ctx().data(|d| d.get_temp(state_id).unwrap_or_default());

        // ── Barra de rutas dual: botón de intercambio centrado respecto al
        // ancho de la ventana, con cada campo a su lado ──
        let mut swap = false;
        let gap = ui.spacing().item_spacing.x;
        let side_w = ((ui.available_width() - 18.0 - gap * 2.0) / 2.0).max(200.0);
        let path_w = (side_w - 170.0).clamp(120.0, 380.0);
        let bar_h = 28.0;
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(side_w, bar_h),
                Layout::right_to_left(Align::Center),
                |ui| {
                    self.path_bar_side(ui, true, &palette, path_w);
                },
            );
            if crate::icons::icon_small_button(
                ui,
                crate::icons::Icon::Swap,
                "Intercambiar izquierda y derecha",
                true,
            )
            .clicked()
            {
                swap = true;
            }
            ui.allocate_ui_with_layout(
                vec2(side_w, bar_h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    self.path_bar_side(ui, false, &palette, path_w);
                },
            );
        });
        if swap {
            self.swap_sides();
        }

        // ── Barra de herramientas: debajo de los campos de ruta cargados ──
        self.ide_toolbar(ui);
        ui.add_space(2.0);

        // ── Pills de filtro, búsqueda y plan de sincronización ──
        let (mut n_all, mut n_diff, mut n_left, mut n_right, mut n_conflict) =
            (0usize, 0usize, 0usize, 0usize, 0usize);
        for e in &self.entries {
            if e.is_dir {
                continue;
            }
            n_all += 1;
            if e.has_diff || e.status != Status::Same {
                n_diff += 1;
            }
            match e.status {
                Status::LeftOnly => n_left += 1,
                Status::RightOnly => n_right += 1,
                Status::Different => n_conflict += 1,
                _ => {}
            }
        }
        let mut sync_plan = false;
        ui.horizontal(|ui| {
            for (f, label, count) in [
                (RowFilter::All, "Todas", n_all),
                (RowFilter::Different, "Diferentes", n_diff),
                (RowFilter::LeftOnly, "Solo izq.", n_left),
                (RowFilter::RightOnly, "Solo der.", n_right),
                (RowFilter::Conflict, "Conflicto", n_conflict),
            ] {
                if ui_filter_pill(ui, &palette, label, Some(count), vstate.filter == f).clicked() {
                    vstate.filter = f;
                }
            }
            ui.label(
                RichText::new("Buscar")
                    .size(density.font_small)
                    .color(palette.text_muted),
            );
            ui.add(
                egui::TextEdit::singleline(&mut vstate.query)
                    .desired_width(160.0)
                    .hint_text("Filtrar por nombre o ruta…"),
            );
            if !vstate.query.is_empty()
                && ui
                    .small_button("×")
                    .on_hover_text("Quitar búsqueda")
                    .clicked()
            {
                vstate.query.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui_primary_button(
                    ui,
                    &palette,
                    "Plan de sincronización…",
                    !self.busy() && self.spec_l.is_some() && self.spec_r.is_some(),
                )
                .on_hover_text(
                    "Simula (dry-run) y aplica cambios entre los dos lados (Ctrl+Mayús+S)",
                )
                .clicked()
                {
                    sync_plan = true;
                }
            });
        });
        if sync_plan {
            self.open_sync();
        }
        ui.add_space(2.0);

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
        let can_l = self.spec_l.as_ref().is_some_and(|s| s.accepts_changes());
        let can_r = self.spec_r.as_ref().is_some_and(|s| s.accepts_changes());
        // Cabeceras por panel: lado, protocolo, ruta, cambios y recuento,
        // con el .gitignore de cada lado, como en la propuesta minimalista.
        let info_l = self.tree_pane_info(true);
        let info_r = self.tree_pane_info(false);
        let n_l = self.entries.iter().filter(|e| e.left.is_some()).count();
        let n_r = self.entries.iter().filter(|e| e.right.is_some()).count();
        ui.columns(2, |c| {
            for (idx, col) in c.iter_mut().enumerate().take(2) {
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
            let mut clicked: Option<(bool, GitCardAction)> = None;
            let ctx = ui.ctx().clone();
            ui.columns(2, |c| {
                if let Some(b) = git_card(&mut c[0], "git_izq", &self.git_l, remote_l.as_deref()) {
                    clicked = Some((true, b));
                }
                if let Some(b) = git_card(&mut c[1], "git_der", &self.git_r, remote_r.as_deref()) {
                    clicked = Some((false, b));
                }
            });
            if let Some((left, act)) = clicked {
                if !self.busy() {
                    match act {
                        GitCardAction::Load(b) => self.on_branch_click(left, b),
                        GitCardAction::CheckoutWorktree => {
                            self.checkout_branch_from_compare(left, &ctx)
                        }
                    }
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
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::B)) {
                self.work_tree_open = !self.work_tree_open;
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

        // Panel lateral: árbol de trabajo unificado. El control para ocultarlo
        // vive en su cabecera; al plegarse queda una franja estrecha con el icono.
        if self.work_tree_open {
            egui::SidePanel::left("ide_work_tree")
                .default_width(250.0)
                .resizable(true)
                .frame(
                    egui::Frame::none()
                        .fill(palette.bg_chrome)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .inner_margin(Margin::symmetric(6.0, 6.0)),
                )
                .show_inside(ui, |ui| {
                    self.work_tree(ui, &palette, density);
                });
        } else {
            egui::SidePanel::left("ide_work_tree_rail")
                .exact_width(30.0)
                .resizable(false)
                .frame(
                    egui::Frame::none()
                        .fill(palette.bg_chrome)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .inner_margin(Margin::symmetric(5.0, 6.0)),
                )
                .show_inside(ui, |ui| {
                    if crate::icons::icon_small_button(
                        ui,
                        crate::icons::Icon::PanelClosed,
                        "Mostrar árbol de trabajo (Ctrl+B)",
                        true,
                    )
                    .clicked()
                    {
                        self.work_tree_open = true;
                    }
                });
        }

        let want_delete = self.folders_rows(
            ui,
            busy,
            can_l,
            can_r,
            dark,
            sel_all,
            want_delete,
            vstate.filter,
            &vstate.query,
        );
        ui.ctx().data_mut(|d| d.insert_temp(state_id, vstate));
        if let Some(side) = want_delete {
            if let Some(p) =
                DeletePrompt::from_selection(&self.entries, &self.selected, can_l, can_r, side)
            {
                self.delete_prompt = Some(p);
            }
        }
    }

    /// Un lado de la barra de rutas dual: historial `[←]` `[→]` `[↻]`, ruta
    /// monoespaciada sobre `bg_chrome` y botón «Examinar…» (local o remoto).
    fn path_bar_side(
        &mut self,
        ui: &mut Ui,
        left: bool,
        palette: &crate::ui::ThemePalette,
        path_w: f32,
    ) {
        let hist_id = egui::Id::new(("ide_path_hist", left));
        let idx_id = egui::Id::new(("ide_path_hist_idx", left));
        let edit_id = egui::Id::new(("ide_path_edit", left));
        let mut hist: Vec<String> = ui.ctx().data(|d| d.get_temp(hist_id).unwrap_or_default());
        let mut idx: usize = ui.ctx().data(|d| d.get_temp(idx_id).unwrap_or(usize::MAX));
        let (back, fwd, refresh, mut browse) = (false, false, false, false);
        let mut reload = false;
        let mut commit: Option<String> = None;
        let remote = {
            let cfg = if left { &self.cfg_l } else { &self.cfg_r };
            cfg.kind != SrcKind::Local
        };
        // Get the current path text for autocomplete
        let path_text = if remote {
            if left {
                self.cfg_l.remote_path.clone()
            } else {
                self.cfg_r.remote_path.clone()
            }
        } else {
            if left {
                self.cfg_l.path.clone()
            } else {
                self.cfg_r.path.clone()
            }
        };
        // PathEdit state for autocomplete
        // Include side in source key to distinguish left from right edits
        let edit_source_key = format!("{}:{}", if left { "l" } else { "r" }, path_text);
        let edit_start_id = egui::Id::new(("ide_path_start", left));
        let stored: Option<PathEdit> = ui.data(|d| d.get_temp(edit_id));
        let mut edit = match stored {
            Some(e) if e.source == edit_source_key => e,
            Some(e) => {
                // Source changed (path changed externally)
                let mut new_edit = PathEdit::new(edit_source_key.clone());
                new_edit.text = path_text.clone();
                new_edit.editing = e.editing;
                new_edit
            }
            None => PathEdit::new(edit_source_key.clone()),
        };
        
        if !edit.editing {
            let resp = ui.add(
                egui::Label::new(
                    RichText::new(elide(&path_text, 48))
                        .monospace()
                        .size(11.5)
                        .color(palette.text_primary),
                )
                .truncate()
                .sense(Sense::click()),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
            if resp.clicked() {
                edit.editing = true;
                edit.text = path_text.clone();
                edit.focus_pending = true;
                edit.clear_suggestions();
                // Store the starting value when entering edit mode
                ui.ctx().data_mut(|d| d.insert_temp(edit_start_id, path_text.clone()));
            }
            #[cfg(test)]
            {
                if left {
                    self.dbg.path_l = Some(resp.rect);
                } else {
                    self.dbg.path_r = Some(resp.rect);
                }
            }
            ui.data_mut(|d| d.insert_temp(edit_id, edit));
            return;
        }

        let ctx = ui.ctx().clone();
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));

        // Sugerencias antes de dibujar el campo para poder aceptar con teclado.
        let spec = if left {
            &self.spec_l
        } else {
            &self.spec_r
        };
        let query_pre = spec
            .as_ref()
            .and_then(|s| ensure_path_rows(&mut edit, s, &ctx));
        let matches_pre = query_pre
            .as_ref()
            .map(|q| path_matches(&edit, q))
            .unwrap_or_default();
        let mut accepted: Option<String> = None;
        if !matches_pre.is_empty() {
            if edit.sel.is_some_and(|i| i >= matches_pre.len()) {
                edit.sel = None;
            }
            let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
            let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
            if down {
                edit.sel = Some(match edit.sel {
                    None => 0,
                    Some(i) => (i + 1) % matches_pre.len(),
                });
            }
            if up {
                edit.sel = Some(match edit.sel {
                    None => matches_pre.len() - 1,
                    Some(0) => matches_pre.len() - 1,
                    Some(i) => i - 1,
                });
            }
            let tab = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
            let enter_selected = edit.sel.is_some()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if tab || enter_selected {
                let idx = edit.sel.unwrap_or(0).min(matches_pre.len() - 1);
                accepted = matches_pre.get(idx).map(|s| s.full.clone());
            }
        }
        if let Some(text) = accepted {
            edit.text = text;
            edit.sel = None;
        }

        let cfg = if left { &mut self.cfg_l } else { &mut self.cfg_r };
        let resp = ui.add(
            egui::TextEdit::singleline(&mut edit.text)
                .id(edit_id.with("edit"))
                .font(egui::FontId::monospace(11.5))
                .text_color(palette.text_primary)
                .desired_width(path_w)
                .frame(false)
                .margin(egui::Margin::symmetric(2.0, 0.0)),
        );
        if edit.focus_pending {
            resp.request_focus();
            edit.focus_pending = false;
        }
        if resp.changed() {
            edit.sel = None;
        }

        // Si el texto cambió (tecleo o sugerencia aceptada) refrescar sugerencias.
        let query = spec
            .as_ref()
            .and_then(|s| ensure_path_rows(&mut edit, s, &ctx));
        let matches = query
            .as_ref()
            .map(|q| path_matches(&edit, q))
            .unwrap_or_default();

        let mut picked = None;
        if !matches.is_empty() {
            let pop_w = path_w.clamp(260.0, 480.0);
            let mut pos = resp.rect.left_bottom() + vec2(0.0, 2.0);
            let screen = ctx.screen_rect();
            pos.x = pos.x.min((screen.right() - pop_w - 4.0).max(4.0));
            picked = show_path_suggestions(
                &ctx,
                edit_id.with("sugerencias"),
                pos,
                pop_w,
                &matches,
                edit.sel,
                palette,
            );
        }

        let mut change = None;
        if let Some(sug) = picked {
            edit.text = sug;
            edit.sel = None;
            resp.request_focus();
            ctx.request_repaint();
        } else if esc {
            edit.editing = false;
            edit.text = path_text.clone();
            edit.clear_suggestions();
            resp.surrender_focus();
        }

        // Detect change: compared against the value when editing started
        let start: String = ui.ctx().data(|d| d.get_temp(edit_start_id).unwrap_or_default());
        let entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let lost_focus = resp.lost_focus();
        let edited = (entered || lost_focus) && !edit.text.is_empty() && edit.text.trim() != start;
        if edited {
            let typed = edit.text.trim().to_string();
            if !typed.is_empty() && typed != start {
                change = Some(typed);
            }
            if entered {
                // When Enter is pressed, surrender focus to trigger the change
                resp.surrender_focus();
            }
        }

        if esc || (lost_focus && !edited) {
            edit.editing = false;
            edit.text = path_text.clone();
            edit.clear_suggestions();
        }

        #[cfg(test)]
        {
            if !edit.editing {
                if left {
                    self.dbg.path_l = Some(resp.rect);
                } else {
                    self.dbg.path_r = Some(resp.rect);
                }
            }
        }

        // Store the updated edit state
        ui.data_mut(|d| d.insert_temp(edit_id, edit));

        // Update the path in cfg if there's a change
        if let Some(new_path) = change {
            if remote {
                cfg.remote_path = new_path.clone();
            } else {
                cfg.path = new_path.clone();
            }
            commit = Some(new_path);
            reload = true;
        }

        if ui
            .button("Examinar…")
            .on_hover_text(if remote {
                "Explora las carpetas del servidor"
            } else {
                "Elige una carpeta local"
            })
            .clicked()
        {
            browse = true;
        }
        if back || fwd {
            idx = if back {
                if idx == usize::MAX {
                    hist.len() - 2
                } else {
                    idx - 1
                }
            } else {
                idx + 1
            };
            if let Some(p) = hist.get(idx).cloned() {
                let cfg = if left {
                    &mut self.cfg_l
                } else {
                    &mut self.cfg_r
                };
                if remote {
                    cfg.remote_path = p;
                } else {
                    cfg.path = p;
                }
                reload = true;
            }
        }
        if let Some(p) = commit {
            if idx != usize::MAX {
                hist.truncate(idx + 1);
            }
            if hist.last().map(String::as_str) != Some(p.as_str()) {
                hist.push(p);
            }
            idx = usize::MAX;
        }
        ui.ctx().data_mut(|d| {
            d.insert_temp(hist_id, hist);
            d.insert_temp(idx_id, idx);
        });
        if refresh {
            if self.spec_l.is_some() && self.spec_r.is_some() {
                self.refresh(&ctx);
            } else {
                self.list_side(left, &ctx);
            }
        }
        if browse {
            if remote {
                self.open_remote_browse(left, &ctx);
            } else if let Some(p) = rfd::FileDialog::new().pick_folder() {
                let cfg = if left {
                    &mut self.cfg_l
                } else {
                    &mut self.cfg_r
                };
                cfg.path = p.display().to_string();
                cfg.kind = SrcKind::Local;
                cfg.site_just_loaded = false;
                cfg.site_name.clear();
                reload = true;
            }
        }
        if reload {
            // Si los dos lados ya son válidos, generar la nueva comparación;
            // si falta alguno, listar el lado elegido para poder completarlo.
            if !self.maybe_autocompare(&ctx) {
                self.list_side(left, &ctx);
            }
        }
    }

    /// Árbol de trabajo unificado del panel lateral: flecha de expansión,
    /// icono, nombre (`text_primary` con cambios / `text_muted` idéntico) e
    /// insignia de estado alineada a la derecha.
    fn work_tree(
        &mut self,
        ui: &mut Ui,
        palette: &crate::ui::ThemePalette,
        density: crate::ui::DensityMetrics,
    ) {
        let mut hide = false;
        ui.horizontal(|ui| {
            if crate::icons::icon_small_button(
                ui,
                crate::icons::Icon::PanelOpen,
                "Ocultar árbol de trabajo (Ctrl+B)",
                true,
            )
            .clicked()
            {
                hide = true;
            }
            ui.label(
                RichText::new("Árbol de trabajo")
                    .strong()
                    .size(density.font_small),
            );
        });
        if hide {
            self.work_tree_open = false;
            return;
        }
        ui.add_space(4.0);
        let visible: Vec<usize> = {
            let mut v = Vec::new();
            let mut hide_below: Option<usize> = None;
            for (i, e) in self.entries.iter().enumerate() {
                if let Some(d) = hide_below {
                    if e.depth > d {
                        continue;
                    }
                    hide_below = None;
                }
                v.push(i);
                if e.is_dir && self.collapsed.contains(&e.rel) {
                    hide_below = Some(e.depth);
                }
            }
            v
        };
        let row_h = density.row_height;
        let font = FontId::proportional(density.font_body);
        let mut toggle: Option<PathBuf> = None;
        let mut select: Option<(usize, bool)> = None;
        let mut open: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_salt("ide_work_tree_rows")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, visible.len(), |ui, range| {
                for &i in &visible[range] {
                    let e = &self.entries[i];
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                    let p = ui.painter();
                    if self.selected.contains(&i) {
                        p.rect_filled(rect, 0.0, palette.accent.linear_multiply(0.20));
                    } else if resp.hovered() {
                        p.rect_filled(rect, 0.0, palette.bg_elevated);
                    }
                    let x0 = rect.left() + 2.0 + e.depth as f32 * density.indent;
                    let cy = rect.center().y;
                    let changed = e.has_diff || e.status != Status::Same;
                    let name_col = if changed {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    };
                    let open_dir = !self.collapsed.contains(&e.rel);
                    if e.is_dir {
                        let col = if changed {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        };
                        let st = Stroke::new(1.4_f32, col);
                        if open_dir {
                            p.line_segment([pos2(x0, cy - 1.5), pos2(x0 + 3.5, cy + 2.0)], st);
                            p.line_segment(
                                [pos2(x0 + 3.5, cy + 2.0), pos2(x0 + 7.0, cy - 1.5)],
                                st,
                            );
                        } else {
                            p.line_segment([pos2(x0 + 1.5, cy - 3.5), pos2(x0 + 5.0, cy)], st);
                            p.line_segment([pos2(x0 + 5.0, cy), pos2(x0 + 1.5, cy + 3.5)], st);
                        }
                    }
                    let icon = if e.is_dir {
                        if open_dir {
                            Icon::FolderOpen
                        } else {
                            Icon::FolderClosed
                        }
                    } else {
                        Icon::File
                    };
                    paint_icon(
                        p,
                        Rect::from_center_size(pos2(x0 + 16.0, cy), vec2(13.0, 13.0)),
                        icon,
                        name_col,
                    );
                    let name = e
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let name_left = x0 + 28.0;
                    let clip = Rect::from_min_max(
                        pos2(name_left, rect.top()),
                        pos2(rect.right() - 24.0, rect.bottom()),
                    );
                    p.with_clip_rect(clip).text(
                        pos2(name_left, cy),
                        Align2::LEFT_CENTER,
                        name,
                        font.clone(),
                        name_col,
                    );
                    crate::status_letter_badge(
                        p,
                        Rect::from_center_size(pos2(rect.right() - 12.0, cy), vec2(18.0, 16.0)),
                        e.status,
                        e.text_diff,
                        e.has_diff,
                        palette,
                        false,
                        e.pending,
                    );
                    let on_arrow = ui
                        .input(|inp| inp.pointer.interact_pos())
                        .is_some_and(|pp| {
                            Rect::from_min_max(
                                pos2(x0 - 2.0, rect.top()),
                                pos2(x0 + 12.0, rect.bottom()),
                            )
                            .contains(pp)
                        });
                    if resp.clicked() {
                        if e.is_dir && on_arrow {
                            toggle = Some(e.rel.clone());
                        } else {
                            select = Some((i, ui.input(|inp| inp.modifiers.command)));
                        }
                    }
                    if resp.double_clicked() {
                        if e.is_dir {
                            toggle = Some(e.rel.clone());
                        } else {
                            open = Some(i);
                        }
                    }
                    resp.on_hover_text(e.rel.display().to_string());
                }
            });
        // Borde derecho del panel (1 px).
        let rect = ui.max_rect();
        ui.painter().vline(
            rect.right() - 0.5,
            rect.y_range(),
            Stroke::new(1.0_f32, palette.border_subtle),
        );
        if let Some(rel) = toggle {
            if !self.collapsed.remove(&rel) {
                self.collapsed.insert(rel);
            }
        }
        if let Some((i, multi)) = select {
            if multi {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
            } else {
                self.selected.clear();
                self.selected.insert(i);
            }
            self.last_clicked = Some(i);
            self.scroll_to_entry = Some(i);
        }
        if let Some(i) = open {
            let ctx = ui.ctx().clone();
            self.open_entry_tab(i, &ctx);
        }
    }
}

/// Filtro de filas de la tabla comparativa (pills de la vista de carpetas).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum RowFilter {
    #[default]
    All,
    Different,
    LeftOnly,
    RightOnly,
    Conflict,
}

/// Estado de la vista de carpetas que no es lógica de negocio (filtro y
/// búsqueda); se guarda en los datos temporales de egui.
#[derive(Clone)]
struct FoldersViewState {
    filter: RowFilter,
    query: String,
}

impl Default for FoldersViewState {
    fn default() -> Self {
        Self {
            filter: RowFilter::All,
            query: String::new(),
        }
    }
}

mod rows;
