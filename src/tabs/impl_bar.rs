use super::*;
impl App {
    // ───────────── Barra de pestañas ─────────────

    pub fn tab_bar(&mut self, ui: &mut Ui) {
        // En la comparación de bases de datos no hay pestañas: el botón de
        // Carpetas también desaparece para dejar solo la vista de base de datos.
        if self.db_compare_open {
            return;
        }
        let mut activate: Option<usize> = None;
        let mut close: Option<u64> = None;
        let mut leave_db = false;
        ui.horizontal(|ui| {
            // ── Pestaña de comparación de carpetas (índice 0) ──
            // Solo icono, sin texto
            let btn_size = 18.0f32;
            let title_pad = 8.0f32;
            let tab_h = ui.spacing().interact_size.y.max(24.0);
            let folder_tab_w = title_pad * 2.0 + btn_size;

            // Medir el ancho de la pestaña de carpetas
            let (folder_tab_rect, folder_tab_resp) =
                ui.allocate_exact_size(vec2(folder_tab_w, tab_h), Sense::click());
            folder_tab_resp.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    self.active == 0 && !self.db_compare_open,
                    "Carpetas".to_string(),
                )
            });

            // Tooltip con las carpetas actualmente comparadas
            if self.spec_l.is_some() && self.spec_r.is_some() {
                let tip = format!(
                    "{}\n{}",
                    self.spec_l.as_ref().unwrap().describe(),
                    self.spec_r.as_ref().unwrap().describe()
                );
                if folder_tab_resp.hovered() {
                    folder_tab_resp.clone().on_hover_text(tip);
                }
            }

            // Mostrar puntero (mano) al pasar por la pestaña
            if folder_tab_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }

            // Detectar clic en la pestaña de carpetas
            if folder_tab_resp.clicked() {
                leave_db = true;
                activate = Some(0);
            }

            // Dibujar fondo de la pestaña (seleccionada / hover)
            let p = ui.painter();
            let folder_selected = self.active == 0 && !self.db_compare_open;
            let folder_visuals = ui.style().interact_selectable(&folder_tab_resp, folder_selected);
            let folder_bg_rect = folder_tab_rect.expand(folder_visuals.expansion);
            if folder_selected || folder_tab_resp.hovered() || folder_tab_resp.highlighted() || folder_tab_resp.has_focus()
            {
                p.rect(
                    folder_bg_rect,
                    folder_visuals.rounding,
                    folder_visuals.weak_bg_fill,
                    folder_visuals.bg_stroke,
                );
            }

            // Dibujar solo el icono de carpeta centrado
            let cy = folder_tab_rect.center().y;
            let icon_sz = tab_h;
            // Centrar el icono horizontalmente
            let icon_x = folder_tab_rect.center().x - icon_sz / 2.0;
            let icon_rect = Rect::from_min_size(pos2(icon_x, cy - icon_sz / 2.0), vec2(icon_sz, icon_sz));
            
            // Icono de carpeta abierta
            let icon_color = folder_visuals.text_color();
            crate::icons::paint_icon(p, icon_rect, crate::icons::Icon::FolderOpen, icon_color);

            ui.separator();

            // ── Pestañas de archivos ──
            for (i, t) in self.tabs.iter().enumerate() {
                let idx = i + 1;
                ui.separator();
                let title_text = format!("{}{}", t.title(), if t.dirty() { " *" } else { "" });
                let tip = format!("{}\n{}", t.left.key(), t.right.key());

                // Tamaños fijos para el botón
                let btn_size = 18.0;
                let btn_margin = 4.0;
                let btn_gap = 4.0;

                // Medir el ancho del texto del título
                let font_id = TextStyle::Button.resolve(ui.style());
                let galley =
                    ui.fonts(|f| f.layout_no_wrap(title_text.clone(), font_id, Color32::WHITE));
                let title_w = galley.size().x;

                // Ancho total de la pestaña: solo el título + botón de cerrar.
                let tab_w = title_pad + title_w + title_pad + btn_gap + btn_size + btn_margin;
                // Alto: el del texto con un pequeño margen, respetando el mínimo de interacción.
                let tab_h = (galley.size().y + 8.0).max(ui.spacing().interact_size.y);

                // Reservar exactamente ese ancho y alto: la pestaña no ocupa el resto de la barra.
                let (tab_rect, tab_resp) =
                    ui.allocate_exact_size(vec2(tab_w, tab_h), Sense::click());
                tab_resp.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        self.active == idx && !self.db_compare_open,
                        title_text.clone(),
                    )
                });

                // Detectar clic en la pestaña
                let tab_clicked = tab_resp.clicked();
                let tab_middle = tab_resp.middle_clicked();

                // Calcular rects internos
                let cy = tab_rect.center().y;
                let btn_x = tab_rect.right() - btn_margin - btn_size;
                let btn_y = cy - btn_size / 2.0;
                let btn_rect = Rect::from_min_size(pos2(btn_x, btn_y), vec2(btn_size, btn_size));
                let title_rect =
                    Rect::from_min_max(tab_rect.min, pos2(btn_x - btn_gap, tab_rect.max.y));

                // Detectar hover/click en botón
                let mouse_pos = tab_resp.hover_pos();
                let btn_hovered = mouse_pos.map(|p| btn_rect.contains(p)).unwrap_or(false);
                let btn_clicked = tab_clicked && btn_hovered;
                let title_clicked = tab_clicked && !btn_hovered;

                // Mostrar puntero (mano) en lugar del cursor de texto al pasar por la pestaña.
                if tab_resp.hovered() || btn_hovered {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }

                if title_clicked {
                    leave_db = true;
                    activate = Some(idx);
                }
                if tab_middle {
                    close = Some(t.id);
                }
                if btn_clicked {
                    close = Some(t.id);
                }

                // Dibujar fondo de la pestaña (seleccionada / hover)
                let p = ui.painter();
                let selected = self.active == idx && !self.db_compare_open;
                let visuals = ui.style().interact_selectable(&tab_resp, selected);
                let bg_rect = tab_rect.expand(visuals.expansion);
                if selected || tab_resp.hovered() || tab_resp.highlighted() || tab_resp.has_focus()
                {
                    p.rect(
                        bg_rect,
                        visuals.rounding,
                        visuals.weak_bg_fill,
                        visuals.bg_stroke,
                    );
                }

                // Dibujar título
                let text_pos = ui
                    .layout()
                    .align_size_within_rect(galley.size(), title_rect.shrink2(vec2(8.0, 4.0)))
                    .min;
                p.galley(text_pos, galley, visuals.text_color());

                // Dibujar botón de cerrar
                let (bg_color, fg_color) = if btn_clicked {
                    (Color32::from_rgb(180, 40, 40), Color32::WHITE)
                } else if btn_hovered {
                    (Color32::from_rgb(220, 60, 60), Color32::WHITE)
                } else {
                    (
                        Color32::from_rgba_unmultiplied(120, 120, 120, 60),
                        Color32::from_rgb(180, 80, 80),
                    )
                };
                p.rect_filled(btn_rect, 4.0, bg_color);
                p.text(
                    btn_rect.center(),
                    Align2::CENTER_CENTER,
                    "×",
                    FontId::proportional(14.0),
                    fg_color,
                );

                // Tooltip
                if btn_hovered {
                    tab_resp.clone().on_hover_text("Cerrar pestaña");
                } else if tab_resp.hovered() {
                    tab_resp.clone().on_hover_text(tip);
                }
            }
        });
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
