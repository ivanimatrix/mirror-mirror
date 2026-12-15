use super::*;

/// Fondo de una pestaña: activa con superficie base y borde superior de
/// acento (2 px); inactiva con chrome y separador derecho sutil (1 px).
fn paint_tab_bg(
    p: &egui::Painter,
    rect: Rect,
    palette: &crate::ui::ThemePalette,
    selected: bool,
    hovered: bool,
) {
    if selected {
        p.rect_filled(rect, 0.0, palette.bg_base);
        p.hline(
            rect.x_range(),
            rect.top() + 1.0,
            egui::Stroke::new(2.0_f32, palette.accent),
        );
    } else {
        let fill = if hovered {
            palette.bg_elevated
        } else {
            palette.bg_chrome
        };
        p.rect_filled(rect, 0.0, fill);
        p.vline(
            rect.right() - 0.5,
            rect.y_range(),
            egui::Stroke::new(1.0_f32, palette.border_subtle),
        );
    }
}

/// Color del texto de una pestaña según su estado.
fn tab_text_color(palette: &crate::ui::ThemePalette, selected: bool, hovered: bool) -> Color32 {
    if selected {
        palette.text_primary
    } else if hovered {
        palette.text_secondary
    } else {
        palette.text_muted
    }
}

/// Etiqueta corta del modo de densidad para el selector de la barra.
fn density_short(mode: crate::ui::DensityMode) -> &'static str {
    match mode {
        crate::ui::DensityMode::Compact => "Compacta",
        crate::ui::DensityMode::Balanced => "Equilibrada",
        crate::ui::DensityMode::Comfortable => "Cómoda",
    }
}

impl App {
    // ───────────── Barra de pestañas ─────────────

    /// Barra de pestañas del IDE: pestaña de carpetas + pestañas de archivo,
    /// botón «+» y controles globales (tema, densidad, preferencias y ayuda).
    pub fn tab_bar(&mut self, ui: &mut Ui) {
        // En la comparación de bases de datos no hay pestañas: el botón de
        // Carpetas también desaparece para dejar solo la vista de base de datos.
        if self.db_compare_open {
            return;
        }
        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        let density = crate::ui::DensityMetrics::from_mode(self.density_mode);
        let bar_h = density.tab_bar_height;
        let mut activate: Option<usize> = None;
        let mut close: Option<u64> = None;
        let mut leave_db = false;
        let mut new_files = false;
        let mut theme_pick: Option<crate::ui::ThemeMode> = None;
        let mut density_pick: Option<crate::ui::DensityMode> = None;

        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(|ui| {
            let font = TextStyle::Button.resolve(ui.style());
            let pad = 10.0f32;
            let icon_sz = 14.0f32;
            let gap = 6.0f32;
            let close_sz = 16.0f32;
            let close_gap = 4.0f32;

            // ── Pestaña de comparación de carpetas (índice 0) ──
            let galley = ui.fonts(|f| {
                f.layout_no_wrap("Carpetas".to_string(), font.clone(), Color32::PLACEHOLDER)
            });
            let folder_w = pad * 2.0 + icon_sz + gap + galley.size().x;
            let (folder_rect, folder_resp) =
                ui.allocate_exact_size(vec2(folder_w, bar_h), Sense::click());
            folder_resp.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    self.active == 0,
                    "Carpetas".to_string(),
                )
            });
            // Tooltip con las carpetas actualmente comparadas
            if let (Some(left), Some(right)) = (&self.spec_l, &self.spec_r) {
                folder_resp.clone().on_hover_text(format!(
                    "{}\n{}",
                    left.describe(),
                    right.describe()
                ));
            }
            let selected = self.active == 0;
            paint_tab_bg(
                ui.painter(),
                folder_rect,
                &palette,
                selected,
                folder_resp.hovered(),
            );
            if folder_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if folder_resp.clicked() {
                leave_db = true;
                activate = Some(0);
            }
            let fg = tab_text_color(&palette, selected, folder_resp.hovered());
            let cy = folder_rect.center().y;
            let icon_rect = Rect::from_min_size(
                pos2(folder_rect.left() + pad, cy - icon_sz / 2.0),
                vec2(icon_sz, icon_sz),
            );
            crate::icons::paint_icon(ui.painter(), icon_rect, Icon::FolderOpen, fg);
            ui.painter().galley(
                pos2(
                    folder_rect.left() + pad + icon_sz + gap,
                    cy - galley.size().y / 2.0,
                ),
                galley,
                fg,
            );

            // ── Pestañas de archivos ──
            for (i, t) in self.tabs.iter().enumerate() {
                let idx = i + 1;
                let title_text = format!("{}{}", t.title(), if t.dirty() { " •" } else { "" });
                let mut tip = format!("{}\n{}", t.left.key(), t.right.key());
                // Add "rama" note for Git branches
                let left_note = t.left.spec.write_note();
                let right_note = t.right.spec.write_note();
                if let (Some(ln), Some(rn)) = (left_note, right_note) {
                    tip = format!("{}\n{} / {}", tip, ln, rn);
                } else if let Some(n) = left_note.or(right_note) {
                    tip = format!("{}\n{}", tip, n);
                }
                let galley = ui.fonts(|f| {
                    f.layout_no_wrap(title_text.clone(), font.clone(), Color32::PLACEHOLDER)
                });
                let is_git = matches!(t.left.spec, Spec::Git { .. })
                    || matches!(t.right.spec, Spec::Git { .. });
                let tab_w = pad * 2.0 + icon_sz + gap + galley.size().x + close_gap + close_sz;
                let (tab_rect, tab_resp) =
                    ui.allocate_exact_size(vec2(tab_w, bar_h), Sense::click());
                tab_resp.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        self.active == idx,
                        title_text.clone(),
                    )
                });

                let tab_clicked = tab_resp.clicked();
                let tab_middle = tab_resp.middle_clicked();

                // Rect del botón de cerrar (a la derecha de la pestaña).
                let cy = tab_rect.center().y;
                let btn_rect = Rect::from_min_size(
                    pos2(tab_rect.right() - close_sz - 4.0, cy - close_sz / 2.0),
                    vec2(close_sz, close_sz),
                );
                let mouse_pos = tab_resp.hover_pos();
                let btn_hovered = mouse_pos.map(|p| btn_rect.contains(p)).unwrap_or(false);
                let btn_clicked = tab_clicked && btn_hovered;
                let title_clicked = tab_clicked && !btn_hovered;

                if tab_resp.hovered() || btn_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if title_clicked {
                    leave_db = true;
                    activate = Some(idx);
                }
                if tab_middle || btn_clicked {
                    close = Some(t.id);
                }

                let selected = self.active == idx;
                paint_tab_bg(
                    ui.painter(),
                    tab_rect,
                    &palette,
                    selected,
                    tab_resp.hovered(),
                );
                let fg = tab_text_color(&palette, selected, tab_resp.hovered());

                // Icono del tipo de sesión: archivo o rama de git.
                let icon_rect = Rect::from_min_size(
                    pos2(tab_rect.left() + pad, cy - icon_sz / 2.0),
                    vec2(icon_sz, icon_sz),
                );
                if is_git {
                    crate::icons::paint_icon(ui.painter(), icon_rect, Icon::Branch, fg);
                } else {
                    crate::icons::paint_icon(ui.painter(), icon_rect, Icon::File, fg);
                }

                // Título
                ui.painter().galley(
                    pos2(
                        tab_rect.left() + pad + icon_sz + gap,
                        cy - galley.size().y / 2.0,
                    ),
                    galley,
                    fg,
                );

                // Botón de cerrar: visible en la pestaña activa o con hover.
                if selected || tab_resp.hovered() {
                    let p = ui.painter();
                    if btn_hovered {
                        p.rect_filled(btn_rect, 4.0, palette.diff_del_bg);
                    }
                    p.text(
                        btn_rect.center(),
                        Align2::CENTER_CENTER,
                        "×",
                        FontId::proportional(13.0),
                        if btn_hovered {
                            palette.diff_del_fg
                        } else {
                            palette.text_muted
                        },
                    );
                }

                // Tooltip
                if btn_hovered {
                    tab_resp.clone().on_hover_text("Cerrar pestaña");
                } else if tab_resp.hovered() {
                    tab_resp.clone().on_hover_text(tip);
                }
            }

            // ── Botón «+»: abrir una nueva comparación de archivos ──
            ui.add_space(4.0);
            if ui
                .add(
                    egui::Button::new(RichText::new("+").size(14.0))
                        .small()
                        .frame(false),
                )
                .on_hover_text("Comparar archivos nuevos…")
                .clicked()
            {
                new_files = true;
            }

            // ── Controles globales a la derecha ──
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if ui.small_button("?").on_hover_text("Ayuda").clicked() {
                    self.show_help = true;
                }
                if crate::icons::icon_only(ui, Icon::Gear, "Preferencias").clicked() {
                    self.show_preferences = true;
                    self.preferences_error = None;
                }
                // Selector compacto de densidad.
                let mut d = self.density_mode;
                egui::ComboBox::from_id_salt("ide-tabbar-density")
                    .selected_text(density_short(d))
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut d, crate::ui::DensityMode::Compact, "Compacta");
                        ui.selectable_value(
                            &mut d,
                            crate::ui::DensityMode::Balanced,
                            "Equilibrada",
                        );
                        ui.selectable_value(&mut d, crate::ui::DensityMode::Comfortable, "Cómoda");
                    });
                if d != self.density_mode {
                    density_pick = Some(d);
                }
                // Segmented toggle de tema [🌙 | ☀].
                ui.spacing_mut().item_spacing.x = 0.0;
                let seg_size = vec2(54.0, 22.0);
                let (seg_rect, seg_resp) = ui.allocate_exact_size(seg_size, Sense::click());
                let dark = self.theme_mode == crate::ui::ThemeMode::Dark;
                let p = ui.painter();
                p.rect(
                    seg_rect,
                    egui::Rounding::same(4.0),
                    palette.bg_chrome,
                    egui::Stroke::new(1.0_f32, palette.border_subtle),
                );
                let half = seg_rect.width() / 2.0;
                let dark_half = Rect::from_min_size(seg_rect.min, vec2(half, seg_rect.height()));
                let light_half = Rect::from_min_size(
                    pos2(seg_rect.min.x + half, seg_rect.min.y),
                    vec2(half, seg_rect.height()),
                );
                let sel = if dark { dark_half } else { light_half };
                p.rect_filled(sel.shrink(1.0), 3.0, palette.bg_elevated);
                crate::icons::paint_icon(
                    p,
                    Rect::from_center_size(dark_half.center(), vec2(11.0, 11.0)),
                    Icon::Moon,
                    if dark {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    },
                );
                crate::icons::paint_icon(
                    p,
                    Rect::from_center_size(light_half.center(), vec2(11.0, 11.0)),
                    Icon::Sun,
                    if dark {
                        palette.text_muted
                    } else {
                        palette.text_primary
                    },
                );
                if seg_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if seg_resp.clicked() {
                    if let Some(pos) = seg_resp.interact_pointer_pos() {
                        let mode = if pos.x < seg_rect.center().x {
                            crate::ui::ThemeMode::Dark
                        } else {
                            crate::ui::ThemeMode::Light
                        };
                        if mode != self.theme_mode {
                            theme_pick = Some(mode);
                        }
                    }
                }
                seg_resp.on_hover_text("Tema oscuro / claro");
            });
        });
        // Borde inferior de la barra (1 px).
        let rect = ui.max_rect();
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0_f32, palette.border_subtle),
        );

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
        if new_files {
            self.pick_two_files(&ctx);
        }
        if let Some(mode) = theme_pick {
            self.theme_mode = mode;
            self.dark = mode == crate::ui::ThemeMode::Dark;
            crate::apply_theme(&ctx, mode, self.density_mode);
            crate::highlight::invalidate_layout_cache();
            self.invalidate_file_layouts();
            self.save_preferences();
        }
        if let Some(d) = density_pick {
            self.density_mode = d;
            crate::apply_theme(&ctx, self.theme_mode, d);
            crate::highlight::invalidate_layout_cache();
            self.invalidate_file_layouts();
            self.save_preferences();
        }
    }

    // ───────────── Ventanas de confirmación ─────────────

    pub fn tab_windows(&mut self, ctx: &egui::Context) {
        // Ventana de atajos de teclado
        if self.show_shortcuts {
            let mut close = false;
            egui::Window::new("Atajos de teclado")
                .collapsible(false)
                .fixed_size([
                    520.0,
                    (ctx.screen_rect().height() * 0.82).clamp(380.0, 680.0),
                ])
                .vscroll(true)
                .fade_in(false)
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
                .fixed_size([450.0, 280.0])
                .vscroll(true)
                .fade_in(false)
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
                .fixed_size([480.0, 190.0])
                .vscroll(true)
                .fade_in(false)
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

        // Cambio de vista con pestañas que tienen cambios sin guardar.
        self.view_switch_window(ctx);

        // Ruta de un archivo del servidor
        if let Some(p) = self.path_prompt.as_mut() {
            let (mut ok, mut cancel) = (false, false);
            egui::Window::new("Archivo del servidor")
                .collapsible(false)
                .fixed_size([480.0, 200.0])
                .vscroll(true)
                .fade_in(false)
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
                    .fixed_size([500.0, 280.0])
                    .vscroll(true)
                    .fade_in(false)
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
}
