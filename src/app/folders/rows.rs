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
        filter: RowFilter,
        query: &str,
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
            let q = query.trim().to_lowercase();
            let query_active = !q.is_empty();
            let filter_active = filter != RowFilter::All;
            let all_plain = !self.only_diff && !filter_active && !query_active;
            let filter_matches = |e: &Entry| match filter {
                RowFilter::All => true,
                RowFilter::Different => e.has_diff || e.status != Status::Same,
                RowFilter::LeftOnly => e.status == Status::LeftOnly,
                RowFilter::RightOnly => e.status == Status::RightOnly,
                RowFilter::Conflict => e.status == Status::Different,
            };
            // Una pasada hacia delante calcula qué entradas cumplen los filtros
            // y qué subárboles quedan ocultos (exclusión, .gitignore, lado de
            // referencia). Las carpetas se deciden después de sus hijos.
            let n = self.entries.len();
            let mut keep = vec![false; n];
            let mut block_below: Option<usize> = None;
            let mut max_depth = 0usize;
            for (i, e) in self.entries.iter().enumerate() {
                max_depth = max_depth.max(e.depth);
                if let Some(d) = block_below {
                    if e.depth > d {
                        continue;
                    }
                    block_below = None;
                }
                let common_ok = !e.excluded
                    && !crate::treeview::hidden_by_gitignore(
                        e, gi_l, hide_gi_l, gi_r, hide_gi_r,
                    )
                    && side_matches(e, self.diff_side);
                if !common_ok {
                    if e.is_dir {
                        block_below = Some(e.depth);
                    }
                    continue;
                }
                if e.is_dir {
                    // Se conserva el «común ok» y la pasada inversa decide si
                    // tiene algún descendiente visible.
                    keep[i] = true;
                    continue;
                }
                let filter_ok = !filter_active || filter_matches(e);
                let query_ok =
                    !query_active || e.rel.to_string_lossy().to_lowercase().contains(&q);
                let diff_ok = if self.only_diff {
                    if self.content_only {
                        content_visible.is_some_and(|set| set.contains(&e.rel))
                    } else {
                        e.has_diff || e.status != Status::Same
                    }
                } else {
                    true
                };
                keep[i] = filter_ok && query_ok && diff_ok;
            }
            // Pasada inversa O(n): una carpeta solo se mantiene si tiene algún
            // hijo visible o, si es una carpeta realmente vacía sin filtros,
            // cuando el modo normal lo permite. Así no quedan carpetas
            // expandidas «vacías» tras aplicar filtros o exclusiones.
            let mut desc_visible = vec![false; max_depth + 2];
            for i in (0..n).rev() {
                let e = &self.entries[i];
                if e.is_dir {
                    let child_depth = e.depth + 1;
                    let has_visible_child = desc_visible
                        .get(child_depth)
                        .copied()
                        .unwrap_or(false);
                    if child_depth < desc_visible.len() {
                        desc_visible[child_depth] = false;
                    }
                    let visible_dir = if keep[i] {
                        let has_raw_desc = self
                            .entries
                            .get(i + 1)
                            .is_some_and(|next| next.depth > e.depth);
                        let dir_filter_ok = match filter {
                            RowFilter::All => true,
                            RowFilter::Different => e.status != Status::Same,
                            RowFilter::LeftOnly => e.status == Status::LeftOnly,
                            RowFilter::RightOnly => e.status == Status::RightOnly,
                            RowFilter::Conflict => e.status == Status::Different,
                        };
                        let dir_diff_ok = !self.only_diff
                            || if self.content_only {
                                is_content_diff_status(e.status)
                            } else {
                                e.status != Status::Same
                            };
                        let self_ok = !query_active
                            && (self.only_diff || filter_active)
                            && dir_filter_ok
                            && dir_diff_ok;
                        has_visible_child
                            || (all_plain && !has_raw_desc)
                            || self_ok
                    } else {
                        false
                    };
                    keep[i] = visible_dir;
                    if visible_dir && e.depth < desc_visible.len() {
                        desc_visible[e.depth] = true;
                    }
                } else if keep[i] && e.depth < desc_visible.len() {
                    desc_visible[e.depth] = true;
                }
            }
            let mut v = Vec::new();
            let mut hide_below: Option<usize> = None;
            for (i, e) in self.entries.iter().enumerate() {
                if let Some(d) = hide_below {
                    if e.depth > d {
                        continue;
                    }
                    hide_below = None;
                }
                if !keep[i] {
                    continue;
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
        let (mut open, mut click, mut rclick, mut menu_act, mut menu_manage, mut exclude_click) = (
            None,
            None::<(usize, bool, bool)>,
            None,
            None::<(usize, MenuAct)>,
            None::<(usize, bool, ManageAct)>,
            None::<usize>,
        );
        let mut open_sync = false;
        let mut toggle: Option<PathBuf> = None;
        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        let density = crate::ui::DensityMetrics::from_mode(self.density_mode);
        let dim = palette.text_muted;
        let font = self.tree_font();
        let meta_font = FontId::proportional(density.font_small);
        let row_h = density.row_height + (font.size - 13.0).max(0.0) * 1.9;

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
                    // Carpeta que contiene diferencias (aunque ella misma exista en ambos lados).
                    let folder_diff = e.is_dir && e.has_diff && e.status == Status::Same;
                    let hovered = ui.rect_contains_pointer(full_rect);
                    if self.selected.contains(&i) {
                        p.rect_filled(full_rect, 0.0, palette.accent.linear_multiply(0.20));
                        p.rect_filled(
                            Rect::from_min_size(full_rect.min, vec2(2.0, row_h)),
                            0.0,
                            palette.accent,
                        );
                    } else if hovered {
                        p.rect_filled(full_rect, 0.0, palette.bg_elevated);
                    }

                    // Columnas: ruta izq | tamaño | fecha | insignia | canal de
                    // acción (48 px) | tamaño der | fecha der | ruta der.
                    let action_w = 48.0;
                    let badge_w = 26.0;
                    let size_w = 64.0;
                    let date_w = 112.0;
                    let mid_w = badge_w + action_w;
                    let half = ((full_rect.width() - mid_w) / 2.0).max(160.0);
                    let path_w = (half - size_w - date_w).max(80.0);
                    let x0 = full_rect.left();
                    let y0 = full_rect.top();
                    let cy = full_rect.center().y;
                    let lr = Rect::from_min_size(full_rect.min, vec2(half, row_h));
                    let rr = Rect::from_min_size(pos2(x0 + half + mid_w, y0), vec2(half, row_h));
                    let lpath = Rect::from_min_size(pos2(x0, y0), vec2(path_w, row_h));
                    let lsize = Rect::from_min_size(pos2(x0 + path_w, y0), vec2(size_w, row_h));
                    let ldate =
                        Rect::from_min_size(pos2(x0 + path_w + size_w, y0), vec2(date_w, row_h));
                    let badge_rect = Rect::from_center_size(
                        pos2(x0 + half + badge_w / 2.0, cy),
                        vec2(18.0, 16.0),
                    );
                    let act_rect =
                        Rect::from_min_size(pos2(x0 + half + badge_w, y0), vec2(action_w, row_h));
                    let rpath = Rect::from_min_size(pos2(rr.left(), y0), vec2(path_w, row_h));
                    let rsize =
                        Rect::from_min_size(pos2(rr.left() + path_w, y0), vec2(size_w, row_h));
                    let rdate = Rect::from_min_size(
                        pos2(rr.left() + path_w + size_w, y0),
                        vec2(date_w, row_h),
                    );

                    let text_col = if folder_diff {
                        status_text(Status::Different, dark)
                    } else if e.status == Status::Same {
                        palette.text_muted
                    } else {
                        status_text(e.status, dark)
                    };
                    let name = e
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let open_dir = !self.collapsed.contains(&e.rel);
                    let indent = density.indent;

                    // Ruta izquierda: flecha de expansión, icono y nombre.
                    if e.left.is_some() {
                        let gx = lpath.left() + 4.0 + e.depth as f32 * indent;
                        if e.is_dir {
                            let st = Stroke::new(
                                1.4_f32,
                                if e.has_diff {
                                    status_text(Status::Different, dark)
                                } else {
                                    dim
                                },
                            );
                            if open_dir {
                                p.line_segment([pos2(gx, cy - 1.5), pos2(gx + 3.5, cy + 2.0)], st);
                                p.line_segment(
                                    [pos2(gx + 3.5, cy + 2.0), pos2(gx + 7.0, cy - 1.5)],
                                    st,
                                );
                            } else {
                                p.line_segment([pos2(gx + 1.5, cy - 3.5), pos2(gx + 5.0, cy)], st);
                                p.line_segment([pos2(gx + 5.0, cy), pos2(gx + 1.5, cy + 3.5)], st);
                            }
                        }
                        if self
                            .git_l
                            .as_ref()
                            .is_some_and(|g| g.dirty.contains(&e.rel))
                        {
                            p.circle_filled(pos2(lpath.left() + 2.0, cy), 2.5, warn_color(dark));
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
                            &p.with_clip_rect(lpath),
                            Rect::from_center_size(pos2(gx + 16.0, cy), vec2(13.0, 13.0)),
                            icon,
                            text_col,
                        );
                        let name_left = gx + 28.0;
                        let clip = Rect::from_min_max(
                            pos2(name_left, y0),
                            pos2(lpath.right() - 2.0, full_rect.bottom()),
                        );
                        p.with_clip_rect(clip).text(
                            pos2(name_left, cy),
                            Align2::LEFT_CENTER,
                            name.clone(),
                            font.clone(),
                            text_col,
                        );
                    }

                    // Ruta derecha: misma estructura que la izquierda
                    // (flecha de expansión, icono y nombre).
                    if e.right.is_some() {
                        let rgx = rpath.left() + 4.0 + e.depth as f32 * indent;
                        if e.is_dir {
                            let st = Stroke::new(
                                1.4_f32,
                                if e.has_diff {
                                    status_text(Status::Different, dark)
                                } else {
                                    dim
                                },
                            );
                            if open_dir {
                                p.line_segment(
                                    [pos2(rgx, cy - 1.5), pos2(rgx + 3.5, cy + 2.0)],
                                    st,
                                );
                                p.line_segment(
                                    [pos2(rgx + 3.5, cy + 2.0), pos2(rgx + 7.0, cy - 1.5)],
                                    st,
                                );
                            } else {
                                p.line_segment(
                                    [pos2(rgx + 1.5, cy - 3.5), pos2(rgx + 5.0, cy)],
                                    st,
                                );
                                p.line_segment(
                                    [pos2(rgx + 5.0, cy), pos2(rgx + 1.5, cy + 3.5)],
                                    st,
                                );
                            }
                        }
                        let ricon = if e.is_dir {
                            if open_dir {
                                Icon::FolderOpen
                            } else {
                                Icon::FolderClosed
                            }
                        } else {
                            Icon::File
                        };
                        paint_icon(
                            &p.with_clip_rect(rpath),
                            Rect::from_center_size(pos2(rgx + 16.0, cy), vec2(13.0, 13.0)),
                            ricon,
                            text_col,
                        );
                        let name_right = rgx + 28.0;
                        let rclip = Rect::from_min_max(
                            pos2(name_right, y0),
                            pos2(rpath.right() - 2.0, full_rect.bottom()),
                        );
                        p.with_clip_rect(rclip).text(
                            pos2(name_right, cy),
                            Align2::LEFT_CENTER,
                            name.clone(),
                            font.clone(),
                            text_col,
                        );
                    }

                    // Tamaños (alineados a la derecha) y fechas, en text_muted.
                    for (meta, sr, dr) in [
                        (e.left.as_ref(), lsize, ldate),
                        (e.right.as_ref(), rsize, rdate),
                    ] {
                        let (size_text, date_text) = match meta {
                            Some(m) => {
                                let dt = fmt_time(m.modified);
                                (
                                    if e.is_dir {
                                        "—".to_string()
                                    } else {
                                        human(m.size)
                                    },
                                    if dt.is_empty() { "—".to_string() } else { dt },
                                )
                            }
                            None => ("—".to_string(), "—".to_string()),
                        };
                        let sg = p.layout_no_wrap(size_text, meta_font.clone(), dim);
                        p.galley(
                            pos2(sr.right() - 6.0 - sg.size().x, cy - sg.size().y / 2.0),
                            sg,
                            dim,
                        );
                        let dg = p.layout_no_wrap(date_text, meta_font.clone(), dim);
                        p.galley(pos2(dr.left() + 4.0, cy - dg.size().y / 2.0), dg, dim);
                    }

                    // Insignia de estado central (M!, M, +, -, =).
                    crate::status_letter_badge(
                        &p,
                        badge_rect,
                        e.status,
                        e.text_diff,
                        e.has_diff,
                        &palette,
                        true,
                        e.pending,
                    );

                    // Canal de acción rápida (48 px): → copiar a la derecha,
                    // ← copiar a la izquierda, ⇄ abrir el diff del archivo.
                    if hovered || self.selected.contains(&i) {
                        let both = e.left.is_some() && e.right.is_some();
                        let acts: [(bool, MenuAct); 3] = [
                            (e.left.is_some() && can_r, MenuAct::ToRight),
                            (e.right.is_some() && can_l, MenuAct::ToLeft),
                            (!e.is_dir && both, MenuAct::Diff),
                        ];
                        for (k, (enabled, act)) in acts.into_iter().enumerate() {
                            let br = Rect::from_min_size(
                                pos2(act_rect.left() + 1.0 + k as f32 * 16.0, cy - 7.0),
                                vec2(14.0, 14.0),
                            );
                            let resp = ui.interact(
                                br,
                                ui.id().with(("fila_accion", i, k)),
                                Sense::click(),
                            );
                            let tip = match k {
                                0 => crate::i18n::tr("Copiar este elemento a la derecha"),
                                1 => crate::i18n::tr("Copiar este elemento a la izquierda"),
                                _ => crate::i18n::tr("Abrir la comparación de este archivo"),
                            };
                            let resp = resp.on_hover_text(tip);
                            let col = if enabled {
                                palette.text_secondary
                            } else {
                                palette.text_muted
                            };
                            if resp.hovered() && enabled {
                                p.rect_filled(br, 3.0, palette.bg_chrome);
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if k == 2 {
                                paint_icon(&p, br.shrink(3.0), Icon::Sync, col);
                            } else {
                                paint_icon(
                                    &p,
                                    br.shrink(2.0),
                                    if k == 0 { Icon::ArrowR } else { Icon::ArrowL },
                                    col,
                                );
                            }
                            if enabled && resp.clicked() {
                                menu_act = Some((i, act));
                            }
                        }
                    }

                    // ¿El clic fue sobre el triángulo de una carpeta?
                    let on_tri = |side: Rect| -> bool {
                        let c = pos2(
                            side.left() + 10.0 + e.depth as f32 * indent,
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
                        if e.left.is_some() && e.is_dir && on_tri(lr) {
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
                        if e.right.is_some() && e.is_dir && on_tri(rr) {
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
                        if menu_icon_item(ui, Icon::ArrowR, crate::i18n::tr("Copiar a la derecha"), e.left.is_some())
                            .clicked()
                        {
                            menu_act = Some((i, MenuAct::ToRight));
                            ui.close_menu();
                        }
                        if !e.is_dir
                            && ui
                                .add_enabled(
                                    e.left.is_some() && e.right.is_some(),
                                    egui::Button::new(crate::i18n::tr("Ver diferencias")),
                                )
                                .clicked()
                        {
                            menu_act = Some((i, MenuAct::Diff));
                            ui.close_menu();
                        }
                        let excl_btn = ui
                            .button(crate::i18n::tr("Excluir…"))
                            .on_hover_text(crate::i18n::tr("Oculta este elemento de ambos paneles sin volver a comparar"));
                        #[cfg(test)]
                        {
                            self.dbg.context_exclude = Some(excl_btn.rect);
                        }
                        if excl_btn.clicked() {
                            exclude_click = Some(i);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_l, egui::Button::new(crate::i18n::tr("Nueva carpeta…")))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::NewDir));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_l, egui::Button::new(crate::i18n::tr("Nuevo archivo…")))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::NewFile));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_l && e.left.is_some(), egui::Button::new(crate::i18n::tr("Renombrar…")))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::Rename));
                            ui.close_menu();
                        }
                        let multi = self.selected.len() > 1;
                        if multi {
                            let sel_btn = ui.add_enabled(
                                can_l,
                                egui::Button::new(crate::trf!("Borrar selección… ({} elementos)", _0 = self.selected.len())),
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
                                    egui::Button::new(crate::i18n::tr("Borrar solo este…")),
                                )
                                .clicked()
                            {
                                menu_manage = Some((i, true, ManageAct::Delete));
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(can_l && e.left.is_some(), egui::Button::new(crate::i18n::tr("Borrar…")))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::Delete));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(ui, Icon::Info, crate::i18n::tr("Propiedades…"), true).clicked() {
                            self.properties =
                                Some(PropertiesDialog::new(true, e, &self.spec_l, &self.entries));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(
                            ui,
                            Icon::Sync,
                            crate::i18n::tr("Sincronización…"),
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
                            crate::i18n::tr("Copiar a la izquierda"),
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
                                    egui::Button::new(crate::i18n::tr("Ver diferencias")),
                                )
                                .clicked()
                        {
                            menu_act = Some((i, MenuAct::Diff));
                            ui.close_menu();
                        }
                        let excl_btn = ui
                            .button(crate::i18n::tr("Excluir…"))
                            .on_hover_text(crate::i18n::tr("Oculta este elemento de ambos paneles sin volver a comparar"));
                        #[cfg(test)]
                        {
                            self.dbg.context_exclude = Some(excl_btn.rect);
                        }
                        if excl_btn.clicked() {
                            exclude_click = Some(i);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_r, egui::Button::new(crate::i18n::tr("Nueva carpeta…")))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::NewDir));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_r, egui::Button::new(crate::i18n::tr("Nuevo archivo…")))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::NewFile));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                can_r && e.right.is_some(),
                                egui::Button::new(crate::i18n::tr("Renombrar…")),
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
                                egui::Button::new(crate::trf!("Borrar selección… ({} elementos)", _0 = self.selected.len())),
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
                                    egui::Button::new(crate::i18n::tr("Borrar solo este…")),
                                )
                                .clicked()
                            {
                                menu_manage = Some((i, false, ManageAct::Delete));
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(can_r && e.right.is_some(), egui::Button::new(crate::i18n::tr("Borrar…")))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::Delete));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(ui, Icon::Info, crate::i18n::tr("Propiedades…"), true).clicked() {
                            self.properties =
                                Some(PropertiesDialog::new(false, e, &self.spec_r, &self.entries));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(
                            ui,
                            Icon::Sync,
                            crate::i18n::tr("Sincronización…"),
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
            let was_collapsed = self.collapsed.remove(&rel);
            if !was_collapsed {
                self.collapsed.insert(rel.clone());
            }
            // Al abrir (o alternar) una carpeta cuyos archivos aún no se han
            // verificado, se adelanta su comparación en paralelo sin esperar
            // al resto del escaneo.
            self.prioritize_folder_scan(&rel);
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
        // La exclusión lanzada desde el menú contextual se aplica tras dibujar
        // las filas: quita la ruta (y su subárbol) de ambos paneles sin volver
        // a lanzar la comparación.
        if let Some(i) = exclude_click {
            let rels: Vec<PathBuf> = if self.selected.contains(&i) && self.selected.len() > 1 {
                self.selected
                    .iter()
                    .filter_map(|&idx| self.entries.get(idx).map(|e| e.rel.clone()))
                    .collect()
            } else {
                self.entries
                    .get(i)
                    .map(|e| e.rel.clone())
                    .into_iter()
                    .collect()
            };
            self.exclude_paths(rels);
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
