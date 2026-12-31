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
        crate::ui::DensityMode::Compact => crate::i18n::tr("Compacta"),
        crate::ui::DensityMode::Balanced => crate::i18n::tr("Equilibrada"),
        crate::ui::DensityMode::Comfortable => crate::i18n::tr("Cómoda"),
    }
}

impl App {
    // ───────────── Fila de controles globales ─────────────

    /// Fila fija de controles globales (tema, densidad, preferencias y ayuda),
    /// siempre visible por encima de la tira de pestañas para que no se
    /// desplace con ellas.
    pub fn tab_controls_bar(&mut self, ui: &mut Ui) {
        // En la comparación de bases de datos esta fila también se oculta.
        if self.db_compare_open {
            return;
        }
        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        let mut theme_pick: Option<crate::ui::ThemeMode> = None;
        let mut density_pick: Option<crate::ui::DensityMode> = None;

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui.small_button("?").on_hover_text(crate::i18n::tr("Ayuda")).clicked() {
                self.show_help = true;
            }
            if crate::icons::icon_only(ui, Icon::Gear, crate::i18n::tr("Preferencias")).clicked() {
                self.show_preferences = true;
                self.preferences_error = None;
            }
            // Selector compacto de densidad.
            let mut d = self.density_mode;
            egui::ComboBox::from_id_salt("ide-tabbar-density")
                .selected_text(density_short(d))
                .width(96.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d, crate::ui::DensityMode::Compact, crate::i18n::tr("Compacta"));
                    ui.selectable_value(
                        &mut d,
                        crate::ui::DensityMode::Balanced,
                        crate::i18n::tr("Equilibrada"),
                    );
                    ui.selectable_value(&mut d, crate::ui::DensityMode::Comfortable, crate::i18n::tr("Cómoda"));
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
            seg_resp.on_hover_text(crate::i18n::tr("Tema oscuro / claro"));
            #[cfg(test)]
            {
                self.dbg.theme_toggle = Some(seg_rect);
            }
        });

        let ctx = ui.ctx().clone();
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

    // ───────────── Barra de pestañas ─────────────

    /// Barra de pestañas del IDE: pestaña de carpetas + pestañas de archivo
    /// con desplazamiento horizontal y flechas cuando no caben.
    ///
    /// Las flechas viven en una zona fija a la derecha de la interfaz, separada
    /// de la tira de pestañas; la tira se recorta antes de esa zona para que
    /// nunca se mezclen ni se solapen.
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

        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let bar_rect = ui.max_rect();
        let strip_top = bar_rect.top();
        let font = TextStyle::Button.resolve(ui.style());
        let pad = 10.0f32;
        let icon_sz = 14.0f32;
        let gap = 6.0f32;
        let close_sz = 16.0f32;
        let close_gap = 4.0f32;
        let plus_space = 4.0f32;

        // ── Medidas previas: anchos de todas las pestañas y del botón «+» ──
        let folder_galley_size = ui.fonts(|f| {
            f.layout_no_wrap(
                crate::i18n::tr("Carpetas").to_string(),
                font.clone(),
                Color32::PLACEHOLDER,
            )
            .size()
        });
        let folder_w = pad * 2.0 + icon_sz + gap + folder_galley_size.x;

        let mut tab_metrics: Vec<(String, f32)> = Vec::with_capacity(self.tabs.len());
        for t in &self.tabs {
            let title_text = format!("{}{}", t.title(), if t.dirty() { " •" } else { "" });
            let title_size = ui.fonts(|f| {
                f.layout_no_wrap(title_text.clone(), font.clone(), Color32::PLACEHOLDER)
                    .size()
            });
            let tab_w = pad * 2.0 + icon_sz + gap + title_size.x + close_gap + close_sz;
            tab_metrics.push((title_text, tab_w));
        }
        let plus_galley_size = ui.fonts(|f| {
            f.layout_no_wrap("+".to_string(), font.clone(), Color32::PLACEHOLDER)
                .size()
        });
        let plus_w = plus_galley_size.x + 12.0;

        let mut tabs_total_w = folder_w;
        for (_, w) in &tab_metrics {
            tabs_total_w += *w;
        }
        tabs_total_w += plus_space + plus_w;

        // ── Zona fija de flechas a la derecha ──
        // Si hay desbordamiento se reserva espacio a la derecha para las dos
        // flechas, con un pequeño hueco y un separador vertical.
        const ARROW_W: f32 = 28.0;
        const ARROW_GAP: f32 = 4.0;
        let arrow_reserved = ARROW_W * 2.0 + ARROW_GAP;
        let strip_max_w = (bar_rect.width() - arrow_reserved).max(1.0);
        let overflow = tabs_total_w > strip_max_w;
        self.tab_scroll_count = if overflow { 2 } else { 0 };
        #[cfg(test)]
        {
            self.dbg.tab_scroll_left = None;
            self.dbg.tab_scroll_right = None;
        }

        let strip_w = if overflow {
            strip_max_w
        } else {
            bar_rect.width().max(1.0)
        };
        let strip_rect = Rect::from_min_size(bar_rect.min, vec2(strip_w, bar_h));
        let max_scroll = if overflow {
            (tabs_total_w - strip_rect.width()).max(0.0)
        } else {
            0.0
        };
        if overflow {
            self.tab_scroll_x = self.tab_scroll_x.clamp(0.0, max_scroll);
        } else {
            self.tab_scroll_x = 0.0;
        }

        // ── Tira de pestañas (recortada a su propia zona) ──
        let strip_painter = ui.painter().with_clip_rect(strip_rect);
        let mut cur_x = strip_rect.left() - self.tab_scroll_x;

        // Pestaña de comparación de carpetas (índice 0).
        {
            let folder_rect = Rect::from_min_size(
                pos2(cur_x, strip_top),
                vec2(folder_w, bar_h),
            );
            let hit_rect = folder_rect.intersect(strip_rect);
            if hit_rect.is_positive() {
                let folder_resp =
                    ui.interact(hit_rect, ui.id().with("tab_folder"), Sense::click());
                folder_resp.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        self.active == 0,
                        crate::i18n::tr("Carpetas").to_string(),
                    )
                });
                if let (Some(left), Some(right)) = (&self.spec_l, &self.spec_r) {
                    folder_resp
                        .clone()
                        .on_hover_text(format!("{}\n{}", left.describe(), right.describe()));
                }
                let selected = self.active == 0;
                paint_tab_bg(
                    &strip_painter,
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
                crate::icons::paint_icon(&strip_painter, icon_rect, Icon::FolderOpen, fg);
                let galley = ui.fonts(|f| {
                    f.layout_no_wrap(
                        crate::i18n::tr("Carpetas").to_string(),
                        font.clone(),
                        Color32::PLACEHOLDER,
                    )
                });
                strip_painter.galley(
                    pos2(
                        folder_rect.left() + pad + icon_sz + gap,
                        cy - galley.size().y / 2.0,
                    ),
                    galley,
                    fg,
                );
            }
            cur_x += folder_w;
        }

        // Pestañas de archivos.
        for (i, t) in self.tabs.iter().enumerate() {
            let idx = i + 1;
            let (title_text, tab_w) = &tab_metrics[i];
            let tab_rect =
                Rect::from_min_size(pos2(cur_x, strip_top), vec2(*tab_w, bar_h));
            cur_x += *tab_w;

            let hit_rect = tab_rect.intersect(strip_rect);
            if !hit_rect.is_positive() {
                continue;
            }

            let mut tip = format!("{}\n{}", t.left.key(), t.right.key());
            let left_note = t.left.spec.write_note();
            let right_note = t.right.spec.write_note();
            if let (Some(ln), Some(rn)) = (left_note, right_note) {
                tip = format!("{}\n{} / {}", tip, ln, rn);
            } else if let Some(n) = left_note.or(right_note) {
                tip = format!("{}\n{}", tip, n);
            }
            let is_git = matches!(t.left.spec, Spec::Git { .. })
                || matches!(t.right.spec, Spec::Git { .. });

            let tab_id = ui.id().with(format!("tab_file_{}", t.id));
            let tab_resp = ui.interact(hit_rect, tab_id, Sense::click());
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

            // Botón de cerrar (a la derecha de la pestaña).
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
                &strip_painter,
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
                crate::icons::paint_icon(&strip_painter, icon_rect, Icon::Branch, fg);
            } else {
                crate::icons::paint_icon(&strip_painter, icon_rect, Icon::File, fg);
            }

            // Título.
            let galley = ui.fonts(|f| {
                f.layout_no_wrap(title_text.clone(), font.clone(), Color32::PLACEHOLDER)
            });
            strip_painter.galley(
                pos2(
                    tab_rect.left() + pad + icon_sz + gap,
                    cy - galley.size().y / 2.0,
                ),
                galley,
                fg,
            );

            // Botón de cerrar: visible en la pestaña activa o con hover.
            if selected || tab_resp.hovered() {
                if btn_hovered {
                    strip_painter.rect_filled(btn_rect, 4.0, palette.diff_del_bg);
                }
                strip_painter.text(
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

            // Tooltip.
            if btn_hovered {
                tab_resp
                    .clone()
                    .on_hover_text(crate::i18n::tr("Cerrar pestaña"));
            } else if tab_resp.hovered() {
                tab_resp.clone().on_hover_text(tip);
            }
        }

        // Botón «+»: abrir una nueva comparación de archivos (al final de la tira).
        cur_x += plus_space;
        {
            let plus_rect = Rect::from_min_size(pos2(cur_x, strip_top), vec2(plus_w, bar_h));
            cur_x += plus_w;
            let hit_rect = plus_rect.intersect(strip_rect);
            if hit_rect.is_positive() {
                let plus_resp = ui.interact(hit_rect, ui.id().with("tab_plus"), Sense::click());
                if plus_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if plus_resp.clicked() {
                    new_files = true;
                }
                let plus_bg = if plus_resp.hovered() {
                    palette.bg_elevated
                } else {
                    palette.bg_chrome
                };
                strip_painter.rect_filled(plus_rect, 4.0, plus_bg);
                let plus_galley = ui.fonts(|f| {
                    f.layout_no_wrap("+".to_string(), font.clone(), Color32::PLACEHOLDER)
                });
                let plus_fg = if plus_resp.hovered() {
                    palette.text_primary
                } else {
                    palette.text_secondary
                };
                strip_painter.galley(
                    pos2(
                        plus_rect.center().x - plus_galley.size().x / 2.0,
                        plus_rect.center().y - plus_galley.size().y / 2.0,
                    ),
                    plus_galley,
                    plus_fg,
                );
                plus_resp.on_hover_text(crate::i18n::tr("Comparar archivos nuevos…"));
            }
        }
        let _ = cur_x;

        // ── Flechas de desplazamiento: zona fija a la derecha ──
        if overflow {
            let left_arrow_rect = Rect::from_min_size(
                pos2(bar_rect.right() - ARROW_W * 2.0, strip_top),
                vec2(ARROW_W, bar_h),
            );
            let right_arrow_rect = Rect::from_min_size(
                pos2(bar_rect.right() - ARROW_W, strip_top),
                vec2(ARROW_W, bar_h),
            );
            let left_enabled = self.tab_scroll_x > 0.5;
            let right_enabled = self.tab_scroll_x < max_scroll - 0.5;

            // Separador vertical entre la tira y los controles.
            let p = ui.painter();
            p.vline(
                left_arrow_rect.left() - 0.5,
                bar_rect.y_range(),
                egui::Stroke::new(1.0_f32, palette.border_subtle),
            );

            let left_resp =
                ui.interact(left_arrow_rect, ui.id().with("tab_scroll_left"), Sense::click());
            let right_resp =
                ui.interact(right_arrow_rect, ui.id().with("tab_scroll_right"), Sense::click());

            let paint_arrow = |p: &egui::Painter,
                               rect: Rect,
                               resp: &egui::Response,
                               icon: Icon,
                               enabled: bool| {
                let bg = if enabled && resp.hovered() {
                    palette.bg_elevated
                } else {
                    palette.bg_chrome
                };
                p.rect_filled(rect, 0.0, bg);
                let fg = if !enabled {
                    palette.text_muted.gamma_multiply(0.5)
                } else if resp.hovered() {
                    palette.text_primary
                } else {
                    palette.text_secondary
                };
                crate::icons::paint_icon(
                    p,
                    Rect::from_center_size(rect.center(), vec2(14.0, 14.0)),
                    icon,
                    fg,
                );
            };
            paint_arrow(
                ui.painter(),
                left_arrow_rect,
                &left_resp,
                Icon::ArrowL,
                left_enabled,
            );
            paint_arrow(
                ui.painter(),
                right_arrow_rect,
                &right_resp,
                Icon::ArrowR,
                right_enabled,
            );

            if left_resp.hovered() && left_enabled {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if right_resp.hovered() && right_enabled {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            left_resp
                .clone()
                .on_hover_text(crate::i18n::tr("Desplazar pestañas a la izquierda"));
            right_resp
                .clone()
                .on_hover_text(crate::i18n::tr("Desplazar pestañas a la derecha"));

            if left_resp.clicked() && left_enabled {
                self.tab_scroll_x = (self.tab_scroll_x - bar_h * 3.0).max(0.0);
                ui.ctx().request_repaint();
            }
            if right_resp.clicked() && right_enabled {
                self.tab_scroll_x = (self.tab_scroll_x + bar_h * 3.0).min(max_scroll);
                ui.ctx().request_repaint();
            }
            #[cfg(test)]
            {
                self.dbg.tab_scroll_left = Some(left_arrow_rect);
                self.dbg.tab_scroll_right = Some(right_arrow_rect);
            }
        }

        // Borde inferior de la barra (1 px).
        ui.painter().hline(
            bar_rect.x_range(),
            bar_rect.bottom() - 0.5,
            egui::Stroke::new(1.0_f32, palette.border_subtle),
        );

        let ctx = ui.ctx().clone();
        if leave_db {
            self.db_compare_open = false;
            self.db_ui.leave();
            self.msg = crate::i18n::tr("Listo").to_string();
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
    }

    // ───────────── Ventanas de confirmación ─────────────

    pub fn tab_windows(&mut self, ctx: &egui::Context) {
        // Ventana de atajos de teclado
        if self.show_shortcuts {
            let mut close = false;
            egui::Window::new(crate::i18n::tr("Atajos de teclado"))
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
                    ui.label(RichText::new(crate::i18n::tr("Comparación de archivos")).strong());
                    ui.add_space(4.0);
                    egui::Grid::new("atajos_archivos").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                        for (keys, what) in [
                            (crate::i18n::tr("Ctrl+Z"), crate::i18n::tr("Deshacer la última edición o fusión")),
                            (crate::i18n::tr("Ctrl+Y / Ctrl+Mayús+Z"), crate::i18n::tr("Rehacer")),
                            (crate::i18n::tr("Ctrl+C / Ctrl+X / Ctrl+V"), crate::i18n::tr("Copiar, cortar y pegar texto")),
                            (crate::i18n::tr("Ctrl+A"), crate::i18n::tr("Seleccionar todo el texto del panel con el foco")),
                            (crate::i18n::tr("Intro / Retroceso"), crate::i18n::tr("Editar el texto como en un editor")),
                            (crate::i18n::tr("F4 / Alt+↓"), crate::i18n::tr("Siguiente diferencia")),
                            (crate::i18n::tr("Mayús+F4 / Alt+↑"), crate::i18n::tr("Diferencia anterior")),
                            (crate::i18n::tr("Ctrl+F"), crate::i18n::tr("Buscar texto")),
                            (crate::i18n::tr("F3 / Mayús+F3"), crate::i18n::tr("Siguiente / anterior coincidencia")),
                            (crate::i18n::tr("Ctrl+G"), crate::i18n::tr("Ir a una línea")),
                            (crate::i18n::tr("Ctrl+S"), crate::i18n::tr("Guardar cambios (lado izquierdo; si no, el derecho)")),
                            (crate::i18n::tr("Flechas / Inicio / Fin"), crate::i18n::tr("Mover el cursor de texto")),
                            (crate::i18n::tr("Ctrl+Inicio / Ctrl+Fin"), crate::i18n::tr("Ir al principio / final del archivo")),
                            (crate::i18n::tr("Ctrl+Flechas"), crate::i18n::tr("Mover el cursor por palabras o párrafos")),
                            (crate::i18n::tr("Mayús+Flechas"), crate::i18n::tr("Seleccionar texto")),
                            (crate::i18n::tr("RePág / AvPág"), crate::i18n::tr("Desplazar el texto una página")),
                            (crate::i18n::tr("Doble clic"), crate::i18n::tr("Seleccionar la palabra bajo el cursor")),
                            (crate::i18n::tr("Escape"), crate::i18n::tr("Contraer la selección de texto")),
                            (crate::i18n::tr("Enter"), crate::i18n::tr("Aceptar en los diálogos")),
                        ] {
                            ui.label(RichText::new(keys).monospace());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(crate::i18n::tr("Comparación de carpetas")).strong());
                    ui.add_space(4.0);
                    egui::Grid::new("atajos_carpetas").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                        for (keys, what) in [
                            (crate::i18n::tr("F5"), crate::i18n::tr("Refrescar la comparación")),
                            (crate::i18n::tr("Ctrl+A"), crate::i18n::tr("Seleccionar todas las filas visibles")),
                            (crate::i18n::tr("Supr"), crate::i18n::tr("Borrar la selección")),
                            (crate::i18n::tr("Ctrl+D"), crate::i18n::tr("Seleccionar diferencias de ambos lados")),
                            (crate::i18n::tr("Ctrl+Mayús+D"), crate::i18n::tr("Diferencias del lado izquierdo: oculta lo que solo existe a la derecha")),
                            (crate::i18n::tr("Ctrl+Alt+D"), crate::i18n::tr("Diferencias del lado derecho: oculta lo que solo existe a la izquierda")),
                            (crate::i18n::tr("Ctrl+Mayús+S"), crate::i18n::tr("Sincronización: simular y aplicar cambios")),
                            (crate::i18n::tr("Ctrl+F"), crate::i18n::tr("Buscar carpetas o archivos en ambos paneles")),
                            (crate::i18n::tr("Clic / Ctrl+clic / Mayús+clic"), crate::i18n::tr("Seleccionar / añadir / seleccionar un rango")),
                            (crate::i18n::tr("Doble clic"), crate::i18n::tr("Abrir un archivo en su propia pestaña")),
                            (crate::i18n::tr("Clic derecho"), crate::i18n::tr("Menú de acciones del lado pulsado")),
                            (crate::i18n::tr("Enter"), crate::i18n::tr("Aceptar en los diálogos")),
                            (crate::i18n::tr("Escape"), crate::i18n::tr("Cerrar los diálogos")),
                        ] {
                            ui.label(RichText::new(keys).monospace());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    if ui.button(crate::i18n::tr("Cerrar")).clicked() {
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
            egui::Window::new(crate::i18n::tr("Acerca de Mirror Mirror"))
                .collapsible(false)
                .fixed_size([450.0, 280.0])
                .vscroll(true)
                .fade_in(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(420.0);
                    ui.heading(crate::i18n::tr("Mirror Mirror"));
                    ui.label(RichText::new(crate::trf!("Versión {}", _0 = env!("CARGO_PKG_VERSION"))).weak());
                    ui.add_space(6.0);
                    ui.label(crate::i18n::tr("Comparador de carpetas, archivos y servidores remotos (SFTP/FTP), con soporte para ramas de git, sesiones guardadas y edición con fusión de diferencias."));
                    ui.add_space(4.0);
                    ui.label(RichText::new(crate::i18n::tr("Licencia MIT.")).weak());
                    ui.add_space(8.0);
                    if ui.button(crate::i18n::tr("Cerrar")).clicked() {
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
                    crate::i18n::tr("Hay cambios sin guardar en esta pestaña. Si la cierras se perderán.")
                }
                TabConfirm::Change { .. } => {
                    crate::i18n::tr("Hay cambios sin guardar en este lado. Si cambias de archivo se perderán.")
                }
            };
            let mut decision: Option<bool> = None;
            egui::Window::new(crate::i18n::tr("Cambios sin guardar"))
                .collapsible(false)
                .fixed_size([480.0, 190.0])
                .vscroll(true)
                .fade_in(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(msg);
                    ui.horizontal(|ui| {
                        if ui.button(crate::i18n::tr("Descartar y continuar")).clicked() {
                            decision = Some(true);
                        }
                        if ui.button(crate::i18n::tr("Cancelar")).clicked() {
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
            egui::Window::new(crate::i18n::tr("Archivo del servidor"))
                .collapsible(false)
                .fixed_size([480.0, 200.0])
                .vscroll(true)
                .fade_in(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_max_width(440.0);
                    ui.label(crate::i18n::tr("Ruta del archivo, relativa a la carpeta remota de la conexión:"));
                    let resp = ui.add(egui::TextEdit::singleline(&mut p.text).desired_width(400.0));
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        ok = true;
                    }
                    ui.horizontal(|ui| {
                        if ui.button(crate::i18n::tr("Abrir")).clicked() {
                            ok = true;
                        }
                        if ui.button(crate::i18n::tr("Cancelar")).clicked() {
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
                        self.msg = crate::i18n::tr("Escribe la ruta del archivo").into();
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
                    parts.push(crate::trf!("«{name_l}» (izquierdo)", name_l = name_l));
                }
                if c.right {
                    parts.push(crate::trf!("«{name_r}» (derecho)", name_r = name_r));
                }
                let (subject, verb) = if parts.len() == 1 {
                    (crate::trf!("El archivo {}", _0 = parts[0]), crate::i18n::tr("cambió"))
                } else {
                    (crate::trf!("Los archivos {}", _0 = parts.join(crate::i18n::tr(" y "))), crate::i18n::tr("cambiaron"))
                };
                let message = crate::trf!("{subject} {verb} en el disco mientras estaba abierto en esta pestaña.", subject = subject, verb = verb);
                let (dirty_l, dirty_r) = self.tabs[i]
                    .diff
                    .as_ref()
                    .map(|d| (d.dirty_l, d.dirty_r))
                    .unwrap_or((false, false));
                let loses = (c.left && dirty_l) || (c.right && dirty_r);
                let mut decision: Option<bool> = None;
                egui::Window::new(crate::i18n::tr("Archivo modificado por otro programa"))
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
                                    crate::i18n::tr("Al recargar se perderán los cambios sin guardar de ese lado."),
                                )
                                .color(warn_color(ui.visuals().dark_mode)),
                            );
                        }
                        ui.add_space(6.0);
                        ui.label(crate::i18n::tr("¿Quieres volver a leerlo desde el disco?"));
                        ui.horizontal(|ui| {
                            if ui.button(crate::i18n::tr("Recargar")).clicked() {
                                decision = Some(true);
                            }
                            if ui.button(crate::i18n::tr("No recargar")).clicked() {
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
