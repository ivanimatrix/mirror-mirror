use super::*;

impl App {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn folders_rows(
        &mut self,
        ui: &mut Ui,
        busy: bool,
        can_l: bool,
        can_r: bool,
        dark: bool,
        sel_all: bool,
        mut want_delete: Option<Option<bool>>,
    ) -> Option<Option<bool>> {
        // El conjunto de «Solo contenido» se cachea mientras no cambien las filas.
        let content_visible: Option<&HashSet<PathBuf>> = if self.only_diff && self.content_only {
            let v = self.entries_version;
            let stale = !matches!(&self.content_cache, Some((cv, _)) if *cv == v);
            if stale {
                let set = content_diff_paths(&self.entries);
                self.content_cache = Some((v, set));
            }
            self.content_cache.as_ref().map(|(_, set)| set)
        } else {
            None
        };
        let visible: Vec<usize> = {
            let gi_l = self.tree_l.gitignore.as_ref();
            let gi_r = self.tree_r.gitignore.as_ref();
            let hide_gi_l = self.tree_l.hide_gitignored;
            let hide_gi_r = self.tree_r.hide_gitignored;
            let mut v = Vec::new();
            let mut hide_below: Option<usize> = None;
            for (i, e) in self.entries.iter().enumerate() {
                if let Some(d) = hide_below {
                    if e.depth > d {
                        continue;
                    }
                    hide_below = None;
                }
                if crate::treeview::hidden_by_gitignore(e, gi_l, hide_gi_l, gi_r, hide_gi_r) {
                    continue;
                }
                // Filtro por panel de referencia: se ocultan las entradas que no
                // existen en el lado elegido (y todo su subárbol).
                if !side_matches(e, self.diff_side) {
                    if e.is_dir {
                        hide_below = Some(e.depth);
                    }
                    continue;
                }
                if self.only_diff {
                    let keep = if self.content_only {
                        content_visible.is_some_and(|set| set.contains(&e.rel))
                    } else {
                        e.has_diff
                    };
                    if !keep {
                        continue;
                    }
                }
                v.push(i);
                if e.is_dir && self.collapsed.contains(&e.rel) {
                    hide_below = Some(e.depth);
                }
            }
            v
        };
        // Seleccionar todo (botón o Ctrl+A): todas las filas visibles.
        let ctrl_a = !busy
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A));
        if sel_all || ctrl_a {
            self.selected = visible.iter().copied().collect();
            self.last_clicked = visible.last().copied();
        }
        let (mut open, mut click, mut rclick, mut menu_act, mut menu_manage) = (
            None,
            None::<(usize, bool, bool)>,
            None,
            None::<(usize, MenuAct)>,
            None::<(usize, bool, ManageAct)>,
        );
        let mut open_sync = false;
        let mut toggle: Option<PathBuf> = None;
        let fg = ui.visuals().text_color();
        let dim = ui.visuals().weak_text_color();
        let acc = accent(dark);
        let font = self.tree_font();
        let row_h = (27.0 + (font.size - 13.0) * 1.9).max(24.0);

        let scroll_offset = self.scroll_to_entry.as_ref().and_then(|idx| {
            visible
                .iter()
                .position(|&v| v == *idx)
                .map(|row| (row as f32 * row_h - ui.available_height() / 2.0).max(0.0))
        });
        if scroll_offset.is_some() {
            self.scroll_to_entry = None;
        }

        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical()
                .id_salt("tabla_carpetas")
                .auto_shrink([false, false]);
            if let Some(off) = scroll_offset {
                area = area.vertical_scroll_offset(off);
            }
            area.show_rows(ui, row_h, visible.len(), |ui, range| {
                let row_w = ui.available_width();
                let can_l = self.spec_l.as_ref().is_some_and(|s| s.writable());
                let can_r = self.spec_r.as_ref().is_some_and(|s| s.writable());
                for &i in &visible[range] {
                    let e = &self.entries[i];
                    // Reserva la fila para avanzar el cursor (layout) sin capturar
                    // clics: las interacciones reales se hacen por lado más abajo.
                    let (full_rect, _) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::hover());
                    #[cfg(test)]
                    self.dbg.rows.push(full_rect);
                    let p = ui.painter().clone();
                    // Sin tinte de fila: el estado se lee en el nombre y en el glifo central.
                    // Carpeta que contiene diferencias (aunque ella misma exista en ambos lados).
                    let folder_diff = e.is_dir && e.has_diff && e.status == Status::Same;
                    if ui.rect_contains_pointer(full_rect) {
                        p.rect_filled(
                            full_rect,
                            0.0,
                            Color32::from_rgba_unmultiplied(
                                128,
                                128,
                                128,
                                if dark { 22 } else { 30 },
                            ),
                        );
                    }
                    if self.selected.contains(&i) {
                        p.rect_filled(
                            full_rect,
                            0.0,
                            Color32::from_rgba_unmultiplied(
                                96,
                                140,
                                214,
                                if dark { 52 } else { 56 },
                            ),
                        );
                        p.rect_filled(
                            Rect::from_min_size(full_rect.min, vec2(2.0, row_h)),
                            0.0,
                            acc,
                        );
                    }

                    let mid = 40.0;
                    let half = (full_rect.width() - mid) / 2.0;
                    let lr = Rect::from_min_size(full_rect.min, vec2(half, row_h));
                    let rr = Rect::from_min_size(
                        pos2(full_rect.min.x + half + mid, full_rect.min.y),
                        vec2(half, row_h),
                    );
                    let text_col = if folder_diff {
                        status_text(Status::Different, dark)
                    } else if e.status == Status::Same {
                        dim
                    } else {
                        status_text(e.status, dark)
                    };
                    let name = e
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();

                    let open_dir = !self.collapsed.contains(&e.rel);
                    for (side, meta, git) in [
                        (lr, e.left.as_ref(), self.git_l.as_ref()),
                        (rr, e.right.as_ref(), self.git_r.as_ref()),
                    ] {
                        let Some(m) = meta else { continue };
                        let dirty = git.is_some_and(|g| g.dirty.contains(&e.rel));
                        paint_side(
                            &p,
                            side,
                            &name,
                            e.depth,
                            e.is_dir,
                            open_dir,
                            m,
                            dirty,
                            e.is_dir && e.has_diff,
                            fg,
                            dim,
                            &font,
                            text_col,
                            false,
                        );
                        if e.is_dir {
                            let x = side.left() + 7.0 + e.depth as f32 * 16.0;
                            let y = side.center().y;
                            let st = Stroke::new(
                                1.4_f32,
                                if e.has_diff {
                                    status_text(Status::Different, dark)
                                } else {
                                    dim
                                },
                            );
                            if open_dir {
                                p.line_segment([pos2(x - 3.5, y - 1.5), pos2(x, y + 2.0)], st);
                                p.line_segment([pos2(x, y + 2.0), pos2(x + 3.5, y - 1.5)], st);
                            } else {
                                p.line_segment([pos2(x - 1.5, y - 3.5), pos2(x + 2.0, y)], st);
                                p.line_segment([pos2(x + 2.0, y), pos2(x - 1.5, y + 3.5)], st);
                            }
                        }
                    }
                    let glyph = status_glyph(e.status, folder_diff);
                    // El glifo central usa exactamente el mismo color que el nombre.
                    paint_icon(
                        &p,
                        Rect::from_center_size(full_rect.center(), vec2(12.0, 12.0)),
                        glyph,
                        text_col,
                    );

                    // ¿El clic fue sobre el triángulo de una carpeta?
                    let on_tri = |side: Rect| -> bool {
                        let c = pos2(
                            side.left() + 13.0 + e.depth as f32 * 16.0,
                            full_rect.center().y,
                        );
                        ui.input(|inp| inp.pointer.interact_pos())
                            .is_some_and(|pp| {
                                Rect::from_center_size(c, vec2(26.0, row_h)).contains(pp)
                            })
                    };

                    // Interacciones separadas por lado; id único por fila y lado.
                    let resp_l = ui.interact(
                        lr,
                        ui.id().with(("fila_lado", i, "L")),
                        Sense::click_and_drag(),
                    );
                    let resp_r = ui.interact(
                        rr,
                        ui.id().with(("fila_lado", i, "R")),
                        Sense::click_and_drag(),
                    );

                    if resp_l.clicked() {
                        if e.is_dir && on_tri(lr) {
                            toggle = Some(e.rel.clone());
                        } else {
                            click = Some((
                                i,
                                ui.input(|inp| inp.modifiers.command),
                                ui.input(|inp| inp.modifiers.shift),
                            ));
                        }
                    }
                    if resp_r.clicked() {
                        if e.is_dir && on_tri(rr) {
                            toggle = Some(e.rel.clone());
                        } else {
                            click = Some((
                                i,
                                ui.input(|inp| inp.modifiers.command),
                                ui.input(|inp| inp.modifiers.shift),
                            ));
                        }
                    }
                    if resp_l.secondary_clicked() || resp_r.secondary_clicked() {
                        rclick = Some(i);
                    }
                    if resp_l.double_clicked() || resp_r.double_clicked() {
                        if e.is_dir {
                            toggle = Some(e.rel.clone());
                        } else {
                            open = Some(i);
                        }
                    }

                    // Menú contextual: uno por lado (exclusivo del lado clicado)
                    resp_l.context_menu(|ui| {
                        if menu_icon_item(ui, Icon::ArrowR, "Copiar a la derecha", e.left.is_some())
                            .clicked()
                        {
                            menu_act = Some((i, MenuAct::ToRight));
                            ui.close_menu();
                        }
                        if !e.is_dir
                            && ui
                                .add_enabled(
                                    e.left.is_some() && e.right.is_some(),
                                    egui::Button::new("Ver diferencias"),
                                )
                                .clicked()
                        {
                            menu_act = Some((i, MenuAct::Diff));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_l, egui::Button::new("Nueva carpeta…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::NewDir));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_l, egui::Button::new("Nuevo archivo…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::NewFile));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_l && e.left.is_some(), egui::Button::new("Renombrar…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::Rename));
                            ui.close_menu();
                        }
                        let multi = self.selected.len() > 1;
                        if multi {
                            let sel_btn = ui.add_enabled(
                                can_l,
                                egui::Button::new(format!(
                                    "Borrar selección… ({} elementos)",
                                    self.selected.len()
                                )),
                            );
                            #[cfg(test)]
                            {
                                self.dbg.context_delete = Some(sel_btn.rect);
                            }
                            if sel_btn.clicked() {
                                want_delete = Some(Some(true));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    can_l && e.left.is_some(),
                                    egui::Button::new("Borrar solo este…"),
                                )
                                .clicked()
                            {
                                menu_manage = Some((i, true, ManageAct::Delete));
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(can_l && e.left.is_some(), egui::Button::new("Borrar…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::Delete));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(ui, Icon::Info, "Propiedades…", true).clicked() {
                            self.properties =
                                Some(PropertiesDialog::new(true, e, &self.spec_l, &self.entries));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(
                            ui,
                            Icon::Sync,
                            "Sincronización…",
                            self.spec_l.is_some() && self.spec_r.is_some(),
                        )
                        .clicked()
                        {
                            open_sync = true;
                            ui.close_menu();
                        }
                    });
                    resp_r.context_menu(|ui| {
                        if menu_icon_item(
                            ui,
                            Icon::ArrowL,
                            "Copiar a la izquierda",
                            e.right.is_some(),
                        )
                        .clicked()
                        {
                            menu_act = Some((i, MenuAct::ToLeft));
                            ui.close_menu();
                        }
                        if !e.is_dir
                            && ui
                                .add_enabled(
                                    e.left.is_some() && e.right.is_some(),
                                    egui::Button::new("Ver diferencias"),
                                )
                                .clicked()
                        {
                            menu_act = Some((i, MenuAct::Diff));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_r, egui::Button::new("Nueva carpeta…"))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::NewDir));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_r, egui::Button::new("Nuevo archivo…"))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::NewFile));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                can_r && e.right.is_some(),
                                egui::Button::new("Renombrar…"),
                            )
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::Rename));
                            ui.close_menu();
                        }
                        let multi = self.selected.len() > 1;
                        if multi {
                            let sel_btn = ui.add_enabled(
                                can_r,
                                egui::Button::new(format!(
                                    "Borrar selección… ({} elementos)",
                                    self.selected.len()
                                )),
                            );
                            #[cfg(test)]
                            {
                                self.dbg.context_delete = Some(sel_btn.rect);
                            }
                            if sel_btn.clicked() {
                                want_delete = Some(Some(false));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    can_r && e.right.is_some(),
                                    egui::Button::new("Borrar solo este…"),
                                )
                                .clicked()
                            {
                                menu_manage = Some((i, false, ManageAct::Delete));
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(can_r && e.right.is_some(), egui::Button::new("Borrar…"))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::Delete));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(ui, Icon::Info, "Propiedades…", true).clicked() {
                            self.properties =
                                Some(PropertiesDialog::new(false, e, &self.spec_r, &self.entries));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(
                            ui,
                            Icon::Sync,
                            "Sincronización…",
                            self.spec_l.is_some() && self.spec_r.is_some(),
                        )
                        .clicked()
                        {
                            open_sync = true;
                            ui.close_menu();
                        }
                    });
                }
            });
        });
        if open_sync {
            self.open_sync();
        }
        if let Some(rel) = toggle {
            if !self.collapsed.remove(&rel) {
                self.collapsed.insert(rel);
            }
        }
        if let Some((i, multi, shift)) = click {
            if shift {
                let anchor = self.last_clicked.unwrap_or(i);
                let (a, b) = (anchor.min(i), anchor.max(i));
                self.selected.clear();
                self.selected.extend(a..=b);
            } else if multi {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
            } else {
                self.selected.clear();
                self.selected.insert(i);
            }
            self.last_clicked = Some(i);
        }
        if let Some(i) = rclick {
            if !self.selected.contains(&i) {
                self.selected.clear();
                self.selected.insert(i);
            }
            self.last_clicked = Some(i);
        }
        if let Some((i, act)) = menu_act {
            match act {
                MenuAct::ToRight => self.request_copy(true, false),
                MenuAct::ToLeft => self.request_copy(false, false),
                MenuAct::Diff => open = Some(i),
            }
        }
        if let Some((i, left, act)) = menu_manage {
            if let Some(e) = self.entries.get(i) {
                let (rel, is_dir, name) = match act {
                    ManageAct::NewDir | ManageAct::NewFile => {
                        // Crear en el lado elegido de forma independiente: si la
                        // carpeta/archivo de esta fila no existe ahí, se usa el
                        // ancestro existente más cercano (nunca se crean carpetas
                        // ajenas para igualar la línea).
                        (
                            manage_parent(&self.entries, e, left),
                            act == ManageAct::NewDir,
                            String::new(),
                        )
                    }
                    ManageAct::Rename => (
                        e.rel.clone(),
                        e.is_dir,
                        e.rel
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    ),
                    ManageAct::Delete => (e.rel.clone(), e.is_dir, String::new()),
                };
                self.manage_prompt = Some(ManagePrompt {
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
        // El borrado lanzado desde un menú contextual se procesa después de
        // dibujar las filas (el menú se crea durante ese dibujo).
        if let Some(side) = want_delete {
            if let Some(p) =
                DeletePrompt::from_selection(&self.entries, &self.selected, can_l, can_r, side)
            {
                self.delete_prompt = Some(p);
            }
        }
        if let Some(i) = open {
            let ctx = ui.ctx().clone();
            self.open_entry_tab(i, &ctx);
        }
        want_delete
    }
}
