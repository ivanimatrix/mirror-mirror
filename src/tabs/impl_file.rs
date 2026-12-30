use super::render::*;
use super::*;
impl App {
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
                ui.label(crate::i18n::tr("Cargando los archivos…"));
            });
            return;
        }

        // La comparación de carpetas no bloquea la edición ni el guardado de
        // archivos: solo otra escritura (guardar, copiar, restaurar, gestionar).
        let busy = self.copying;
        let tab_id = self.tabs[ti].id;
        let (lref, rref) = (self.tabs[ti].left.clone(), self.tabs[ti].right.clone());
        let (can_l, can_r) = (lref.spec.accepts_changes(), rref.spec.accepts_changes());
        let (lkey, rkey) = (lref.key(), rref.key());
        let diff_highlight = self.diff_highlight;
        let diff_palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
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
                crate::trf!("Restaura «{}» ({}) a como estaba antes de guardar a las {}", _0 = rec.file.rel.display(), _1 = if rec.left { crate::i18n::tr("izquierda") } else { crate::i18n::tr("derecha") }, _2 = rec.when)
            })
            .unwrap_or_default();

        let (mut discard, mut do_undo, mut do_redo, mut undo_save) = (false, false, false, false);
        let mut new_view: Option<(bool, usize)> = None;
        // Hay que volver a calcular el resaltado (se editó o se fusionó algo).
        let mut hl_stale = false;
        let mut new_hl: Option<bool> = None;
        let mut new_wrap: Option<bool> = None;
        let mut new_semantic: Option<bool> = None;
        let mut new_structural: Option<bool> = None;
        let mut new_csv_table: Option<bool> = None;
        let mut nav: Option<bool> = None; // Some(true) = siguiente
        let mut merge_all: Option<bool> = None;
        let mut merge_sel: Option<bool> = None;
        let mut copy_whole_to: Option<bool> = None;
        let mut recompare = false;
        let mut toggle_ro = false;
        let ro_id = egui::Id::new(("diff_read_only", tab_id));
        let read_only = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(ro_id).unwrap_or(false));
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
                ui.label(RichText::new(format!("+{}", d.added)).color(diff_palette.diff_add_fg));
                ui.label(RichText::new(format!("-{}", d.removed)).color(diff_palette.diff_del_fg));
                if dirty {
                    ui.label(RichText::new(crate::i18n::tr("Cambios sin guardar")).color(warn_color(ui.visuals().dark_mode)));
                }
                ui.separator();
                if icon_button(ui, Icon::Undo, crate::i18n::tr("Deshacer"), d.can_undo())
                    .on_hover_text(crate::i18n::tr("Deshace la última edición o fusión aún sin guardar (Ctrl+Z)."))
                    .clicked()
                {
                    do_undo = true;
                }
                if icon_button(ui, Icon::Redo, crate::i18n::tr("Rehacer"), d.can_redo())
                    .on_hover_text("Ctrl+Y")
                    .clicked()
                {
                    do_redo = true;
                }
                if ui
                    .add_enabled(dirty && !busy, egui::Button::new(crate::i18n::tr("Descartar todo")))
                    .on_hover_text(crate::i18n::tr("Vuelve a cargar los archivos de ambos lados"))
                    .clicked()
                {
                    discard = true;
                }
                ui.separator();
                if ui
                    .add_enabled(undo_save_idx.is_some() && !dirty && !busy, egui::Button::new(crate::i18n::tr("Deshacer guardado")))
                    .on_hover_text(if undo_save_idx.is_some() {
                        undo_save_tip.as_str()
                    } else {
                        crate::i18n::tr("No hay guardados de estos archivos que deshacer en esta sesión")
                    })
                    .clicked()
                {
                    undo_save = true;
                }
                ui.separator();
                let both = d.editable_now() && d.info_l.is_some() && d.info_r.is_some();
                ui.label(crate::i18n::tr("Igualar saltos de línea:"));
                if ui
                    .add_enabled(both && can_r, egui::Button::new(crate::i18n::tr("Derecha como la izquierda")))
                    .on_hover_text(crate::i18n::tr("Usa en la derecha el estilo de saltos de línea de la izquierda (se aplica al guardar)"))
                    .clicked()
                {
                    meta_act = Some(MetaAct::Match(false));
                }
                if ui
                    .add_enabled(both && can_l, egui::Button::new(crate::i18n::tr("Izquierda como la derecha")))
                    .on_hover_text(crate::i18n::tr("Usa en la izquierda el estilo de saltos de línea de la derecha (se aplica al guardar)"))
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
                    .checkbox(&mut hl, crate::i18n::tr("Resaltar sintaxis"))
                    .on_hover_text(crate::i18n::tr("Colorea el código de ambos archivos según su tipo.\nSe calcula en segundo plano para no retrasar la carga."))
                    .changed()
                {
                    new_hl = Some(hl);
                }
                if hl_pending {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(crate::i18n::tr("Resaltando…")).weak().size(12.0));
                }
                let mut wrap = d.wrap;
                if ui
                    .checkbox(&mut wrap, crate::i18n::tr("Ajustar líneas (Word Wrap)"))
                    .on_hover_text(crate::i18n::tr("Ajusta las líneas largas al ancho del panel (word wrap).\nDesactivado, el texto se desplaza horizontalmente."))
                    .changed()
                {
                    new_wrap = Some(wrap);
                }
                let mut semantic = d.semantic;
                if ui
                    .checkbox(&mut semantic, crate::i18n::tr("Diff semántico"))
                    .on_hover_text(crate::i18n::tr("Ordena las claves de JSON, YAML y TOML y alinea las columnas de CSV/TSV antes de comparar.\nAsí dos archivos equivalentes con distinto orden no se marcan como diferentes.\nLa vista normalizada es de solo lectura."))
                    .changed()
                {
                    new_semantic = Some(semantic);
                }
                let mut structural = d.structural;
                if ui
                    .add_enabled(d.note.is_none(), egui::Checkbox::new(&mut structural, crate::i18n::tr("Por nodos")))
                    .on_hover_text(crate::i18n::tr("Comparación estructural de JSON, YAML, TOML y XML: diferencias por nodo con su ruta ($.usuario.nombre), expandibles y contraíbles.\nVista de solo lectura; la comparación textual sigue disponible."))
                    .changed()
                {
                    new_structural = Some(structural);
                }
                let mut csv_t = d.csv_table;
                if ui
                    .add_enabled(d.note.is_none(), egui::Checkbox::new(&mut csv_t, crate::i18n::tr("Tabla CSV")))
                    .on_hover_text(crate::i18n::tr("Comparación tabular de CSV/TSV: registros alineados por columnas clave, con filas agregadas/eliminadas y celdas modificadas.\nVista de solo lectura; también se puede comparar como texto."))
                    .changed()
                {
                    new_csv_table = Some(csv_t);
                }
                ui.separator();
                ui.label(RichText::new(crate::i18n::tr("Ver:")).strong());
                let mut all = d.show_all;
                ui.selectable_value(&mut all, true, crate::i18n::tr("Todo el código"))
                    .on_hover_text(crate::i18n::tr("Muestra el contenido completo de ambos archivos, con las diferencias resaltadas."));
                ui.selectable_value(&mut all, false, crate::i18n::tr("Solo diferencias"))
                    .on_hover_text(crate::i18n::tr("Oculta las líneas iguales (clic en «···» para mostrarlas).\nLas líneas que acabas de pasar siguen visibles."));
                let mut ctx_lines = d.context;
                if !all {
                    ui.label(crate::i18n::tr("con"));
                    egui::ComboBox::new("ctx_lines", "")
                        .width(95.0)
                        .selected_text(crate::trf!("{ctx_lines} líneas", ctx_lines = ctx_lines))
                        .show_ui(ui, |ui| {
                            for n in [0usize, 1, 2, 3, 5, 10, 20] {
                                ui.selectable_value(&mut ctx_lines, n, crate::trf!("{n} líneas", n = n));
                            }
                        });
                    ui.label(crate::i18n::tr("de contexto"));
                }
                if all != d.show_all || ctx_lines != d.context {
                    new_view = Some((all, ctx_lines));
                }
                ui.separator();
                let n = d.hunks.len();
                let can_nav = n > 0 && d.note.is_none();
                if icon_button(ui, Icon::ArrowU, crate::i18n::tr("Anterior"), can_nav)
                    .on_hover_text(crate::i18n::tr("Diferencia anterior (Mayús+F4 o Alt+Flecha arriba)"))
                    .clicked()
                {
                    nav = Some(false);
                }
                if icon_button(ui, Icon::ArrowD, crate::i18n::tr("Siguiente"), can_nav)
                    .on_hover_text(crate::i18n::tr("Diferencia siguiente (F4 o Alt+Flecha abajo)"))
                    .clicked()
                {
                    nav = Some(true);
                }
                let changed = d
                    .hunks
                    .iter()
                    .filter(|&&(s, e)| {
                        d.rows[s..e]
                            .iter()
                            .any(|r| r.kind == crate::diffview::Kind::Changed)
                    })
                    .count();
                let text = match (n, d.current_hunk()) {
                    (0, _) => crate::i18n::tr("Sin diferencias").to_string(),
                    (n, Some(h)) => crate::trf!("Diferencia {} de {n} · {} Diffs: {}+, {}-, {changed}≠", _0 = h + 1, n = n, _1 = n, _2 = d.added, _3 = d.removed, changed = changed),
                    (n, None) => {
                        crate::trf!("{n} Diffs: {}+, {}-, {changed}≠", n = n, _0 = d.added, _1 = d.removed, changed = changed)
                    }
                };
                ui.label(RichText::new(text).weak());
                ui.separator();
                // Búsqueda en el archivo del lado con foco.
                let side = d.focus_left;
                let mut q = d.search(side).query.clone();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut q)
                        .desired_width(140.0)
                        .hint_text(crate::i18n::tr("Buscar en el archivo…")),
                );
                if resp.changed() {
                    let s = d.search_mut(side);
                    s.query = q;
                    s.open = true;
                    d.run_search(side, false);
                    d.search_jump(side);
                }
                if ui
                    .small_button("‹")
                    .on_hover_text(crate::i18n::tr("Coincidencia anterior (Mayús+F3)"))
                    .clicked()
                {
                    d.search_step(side, false);
                }
                if ui
                    .small_button("›")
                    .on_hover_text(crate::i18n::tr("Coincidencia siguiente (F3)"))
                    .clicked()
                {
                    d.search_step(side, true);
                }
                ui.separator();
                // Modo de edición y recálculo (la fusión tiene su propia barra).
                if ui
                    .button(if read_only {
                        crate::i18n::tr("Edición: Solo lectura")
                    } else {
                        crate::i18n::tr("Edición: Ambos")
                    })
                    .on_hover_text(crate::i18n::tr("Alterna entre editar ambos lados y vista de solo lectura"))
                    .clicked()
                {
                    toggle_ro = true;
                }
                if ui
                    .button(crate::i18n::tr("Recomparar"))
                    .on_hover_text(crate::i18n::tr("Recalcula las diferencias con el contenido actual"))
                    .clicked()
                {
                    recompare = true;
                }
            });

            // ───── Barra de fusión ─────
            // Todas las acciones que trasladan contenido entre los dos archivos
            // viven juntas aquí, lejos de las opciones de vista y edición.
            let can_merge = d.note.is_none() && d.editable_now() && !read_only && !busy;
            let can_copy = d.editable_now() && !dirty && !busy;
            egui::Frame::none()
                .fill(ui.visuals().faint_bg_color)
                .rounding(6.0)
                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(crate::i18n::tr("Fusión")).strong());
                        ui.separator();
                        // Izquierda → derecha.
                        if icon_button(
                            ui,
                            Icon::ArrowR,
                            crate::i18n::tr("Fusionar todo"),
                            can_merge && can_r && !d.hunks.is_empty(),
                        )
                        .on_hover_text(crate::i18n::tr("Pasa todas las diferencias de izquierda a derecha"))
                        .clicked()
                        {
                            merge_all = Some(true);
                        }
                        if icon_button(
                            ui,
                            Icon::ArrowR,
                            crate::i18n::tr("Fusionar selección"),
                            can_merge && can_r && d.selection_has_changes(),
                        )
                        .on_hover_text(crate::i18n::tr("Pasa la selección de izquierda a derecha"))
                        .clicked()
                        {
                            merge_sel = Some(true);
                        }
                        if icon_button(
                            ui,
                            Icon::ArrowR,
                            crate::i18n::tr("Copiar archivo completo"),
                            can_copy && can_r,
                        )
                        .on_hover_text(crate::i18n::tr("Reemplaza el archivo derecho por el izquierdo completo"))
                        .clicked()
                        {
                            copy_whole_to = Some(true);
                        }
                        ui.separator();
                        // Derecha → izquierda.
                        if icon_button(
                            ui,
                            Icon::ArrowL,
                            crate::i18n::tr("Fusión selección"),
                            can_merge && can_l && d.selection_has_changes(),
                        )
                        .on_hover_text(crate::i18n::tr("Pasa la selección de derecha a izquierda"))
                        .clicked()
                        {
                            merge_sel = Some(false);
                        }
                        if icon_button(
                            ui,
                            Icon::ArrowL,
                            crate::i18n::tr("Copiar archivo completo"),
                            can_copy && can_l,
                        )
                        .on_hover_text(crate::i18n::tr("Reemplaza el archivo izquierdo por el derecho completo"))
                        .clicked()
                        {
                            copy_whole_to = Some(false);
                        }
                    });
                });
            ui.add_space(2.0);
            let diffs = d.meta_diffs();
            if d.note.is_none() && !diffs.is_empty() {
                ui.label(
                    RichText::new(crate::trf!("Difieren: {}", _0 = diffs.join(", ")))
                        .color(warn_color(ui.visuals().dark_mode))
                        .size(12.5),
                );
            }
            ui.separator();

            // ───── Un panel por archivo, alineado con su columna ─────
            let total = ui.available_width();
            let gut = if d.editable_now() { 58.0 } else { 2.0 };
            let w = ((total - gut) / 2.0).max(220.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(w);
                        side_panel(
                            ui,
                            true,
                            tab_id,
                            d,
                            &lref,
                            can_l,
                            busy,
                            &mut out_l,
                            &self.sites,
                        );
                    });
                    ui.add_space(gut);
                    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(w);
                        side_panel(
                            ui,
                            false,
                            tab_id,
                            d,
                            &rref,
                            can_r,
                            busy,
                            &mut out_r,
                            &self.sites,
                        );
                    });
                });
            });
            // Una sola sección para la metadata de ambos archivos: se despliega
            // y colapsa con una única acción.
            if d.note.is_none() {
                meta_section(ui, d, can_l, can_r, &mut out_l, &mut out_r);
            }
            ui.add_space(4.0);

            let has_marks = !d.applied_l.is_empty() || !d.applied_r.is_empty();
            let n_diffs = d.added + d.removed;
            if let Some(note) = &d.note {
                ui.label(RichText::new(note).weak());
            } else {
                if n_diffs == 0 {
                    let text = if has_marks {
                        crate::i18n::tr("Ya no hay diferencias de texto: ambos lados quedaron iguales.").to_string()
                    } else if diffs.is_empty() {
                        crate::i18n::tr("El contenido es idéntico, incluidos saltos de línea y metadatos.")
                            .to_string()
                    } else {
                        crate::trf!("El texto es igual, pero difieren: {}.", _0 = diffs.join(", "))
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
                        RichText::new(crate::i18n::tr("Vista de solo lectura: un archivo no es UTF-8. Puedes copiarlo completo."))
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(12.0),
                    );
                } else {
                    if d.semantic {
                        ui.label(
                            RichText::new(
                                crate::i18n::tr("Diff semántico: vista normalizada y de solo lectura. Desactiva la casilla para volver al texto original."),
                            )
                            .weak()
                            .size(12.0),
                        );
                    } else {
                        ui.label(
                            RichText::new(
                                crate::i18n::tr("Haz clic en el texto para escribir directamente; el cursor y la selección funcionan como en un editor. Doble clic: palabra · Clic en el margen o Ctrl+clic: fila · Doble clic en el margen: bloque · Flechas izquierda/derecha: pasar el bloque · En turquesa: lo que pasaste · Ctrl+F buscar · Ctrl+G ir a línea"),
                            )
                            .weak()
                            .size(12.0),
                        );
                    }
                    // La misma vista alineada sirve para ver las diferencias y editar.
                    if !modal_open {
                        let can_edit = d.editable_now() && !read_only;
                        act = paint_diff_with_font(
                            ui,
                            d,
                            can_l && can_edit,
                            can_r && can_edit,
                            &file_font,
                        );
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
        if let Some(semantic) = new_semantic {
            self.diff_semantic = semantic;
            for t in self.tabs.iter_mut() {
                if let Some(d) = t.diff.as_mut() {
                    d.set_semantic(semantic, &t.left.name(), &t.right.name());
                }
            }
        }
        if let Some(structural) = new_structural {
            if let Some(d) = self.tabs[ti].diff.as_mut() {
                d.set_structural(structural, &lref.name(), &rref.name());
            }
        }
        if let Some(csv_t) = new_csv_table {
            if let Some(d) = self.tabs[ti].diff.as_mut() {
                d.set_csv_table(csv_t, &lref.name(), &rref.name());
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
            if keys.save && !busy && d.editable_now() {
                if d.dirty_l {
                    out_l.save = true;
                } else if d.dirty_r {
                    out_r.save = true;
                }
            }
            if let Some(to_right) = act.apply_sel {
                d.apply_selection(to_right);
                hl_stale = true;
            }
            if let Some((h, to_right)) = act.hunk {
                d.apply_hunk(h, to_right);
                hl_stale = true;
            }
            if let Some(to_right) = merge_all {
                let set: std::collections::BTreeSet<usize> = d
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.kind != crate::diffview::Kind::Same)
                    .map(|(i, _)| i)
                    .collect();
                d.apply_rows(&set, to_right);
                hl_stale = true;
            }
            if let Some(to_right) = merge_sel {
                d.apply_selection(to_right);
                hl_stale = true;
            }
            if recompare {
                d.refresh_diff();
                hl_stale = true;
            }
        }
        if toggle_ro {
            ui.ctx().data_mut(|d| d.insert_temp(ro_id, !read_only));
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
        if let Some(to_right) = copy_whole_to {
            self.copy_whole(tab_id, to_right, &ctx);
        }
        // Mientras haya una comparación de fondo, repinta para aplicar el
        // resultado en cuanto llegue (sin bloquear la interfaz).
        if self.tabs[ti]
            .diff
            .as_ref()
            .is_some_and(|d| d.diff_pending())
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
        }
        for (left, ch) in [(true, out_l.change.take()), (false, out_r.change.take())] {
            let Some(ch) = ch else {
                continue;
            };
            match ch {
                FileChange::Local(p) => self.change_file(tab_id, left, local_ref(&p), &ctx),
                FileChange::Path(text) => {
                    let cur = if left { &lref } else { &rref };
                    match ref_from_path_text(cur, &text) {
                        Ok(new) => self.change_file(tab_id, left, new, &ctx),
                        Err(e) => self.msg = e,
                    }
                }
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
