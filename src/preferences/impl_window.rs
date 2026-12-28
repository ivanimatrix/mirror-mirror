use super::*;

/// Nombre visible de cada modo de densidad.
fn density_label(mode: DensityMode) -> &'static str {
    match mode {
        DensityMode::Compact => crate::i18n::tr("Compacta"),
        DensityMode::Balanced => crate::i18n::tr("Equilibrada"),
        DensityMode::Comfortable => crate::i18n::tr("Cómoda"),
    }
}

impl App {
    /// Ventana de preferencias: secciones a la izquierda y opciones a la derecha.
    pub fn preferences_window(&mut self, ctx: &egui::Context) {
        if !self.show_preferences {
            return;
        }
        self.poll_font_scan();
        if matches!(self.preferences_section, 1 | 2) {
            self.ensure_font_scan(ctx);
        }

        let mut open = true;
        let mut close = false;
        let palette = crate::ui::palette_for(ctx);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "preferences-window",
            crate::i18n::tr("Preferencias"),
            vec2(720.0, 500.0),
            &mut open,
            |ui| {
                let body_height = (ui.available_height() - 38.0).max(220.0);
                ui.horizontal_top(|ui| {
                    // Panel izquierdo: listado de secciones.
                    ui.allocate_ui_with_layout(
                        vec2(198.0, body_height),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.label(RichText::new(crate::i18n::tr("Secciones")).strong().size(11.0));
                            ui.add_space(6.0);
                            if ui
                                .selectable_label(self.preferences_section == 0, crate::i18n::tr("General"))
                                .clicked()
                            {
                                self.preferences_section = 0;
                            }
                            if ui
                                .selectable_label(
                                    self.preferences_section == 1,
                                    crate::i18n::tr("Comparar Carpetas"),
                                )
                                .clicked()
                            {
                                self.preferences_section = 1;
                            }
                            if ui
                                .selectable_label(
                                    self.preferences_section == 2,
                                    crate::i18n::tr("Comparar archivos"),
                                )
                                .clicked()
                            {
                                self.preferences_section = 2;
                            }
                            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                                ui.label(
                                    RichText::new(crate::trf!("Mirror Mirror {}", _0 = env!("CARGO_PKG_VERSION")))
                                    .weak()
                                    .size(10.0),
                                );
                                ui.label(
                                    RichText::new(crate::i18n::tr("Las preferencias se guardan solas."))
                                        .weak()
                                        .size(9.5),
                                );
                            });
                        },
                    );
                    ui.separator();

                    // Panel derecho: opciones de la sección elegida.
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .id_salt("preferences-content")
                            .auto_shrink([false, false])
                            .show(ui, |ui| match self.preferences_section {
                                1 => self.compare_folders_preferences(ui, ctx),
                                2 => self.compare_files_preferences(ui, ctx),
                                _ => self.general_preferences(ui, ctx),
                            });
                    });
                });

                ui.add_space(4.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if let Some(error) = &self.preferences_error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(crate::i18n::tr("Cerrar")).clicked() {
                            close = true;
                        }
                    });
                });
            },
        );
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if !open || close {
            self.show_preferences = false;
        }
    }

    pub(super) fn general_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let dark = ui.visuals().dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ui.visuals().widgets.noninteractive.bg_stroke.color;

        ui.heading(crate::i18n::tr("General"));
        ui.label(
            RichText::new(crate::i18n::tr("Apariencia y opciones básicas de la aplicación."))
                .weak()
                .size(11.0),
        );
        ui.add_space(12.0);

        Frame::none()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border))
            .rounding(4.0)
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(crate::i18n::tr("Apariencia")).strong().size(12.5));
                ui.label(RichText::new(crate::i18n::tr("Selecciona el tema de la aplicación.")).size(11.5));
                ui.add_space(8.0);
                let mut selected = self.dark;
                ui.horizontal(|ui| {
                    ui.radio_value(&mut selected, false, crate::i18n::tr("Claro"));
                    ui.add_space(14.0);
                    ui.radio_value(&mut selected, true, crate::i18n::tr("Oscuro"));
                });
                if selected != self.dark {
                    self.dark = selected;
                    self.theme_mode = if selected {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                    crate::apply_theme(ctx, self.theme_mode, self.density_mode);
                    crate::highlight::invalidate_layout_cache();
                    self.invalidate_file_layouts();
                    self.save_preferences();
                }

                ui.add_space(12.0);
                ui.label(RichText::new(crate::i18n::tr("Densidad")).strong().size(12.5));
                ui.label(
                    RichText::new(crate::i18n::tr("Altura de filas, tamaño de texto y espaciado de la interfaz."))
                        .size(11.5),
                );
                ui.add_space(8.0);
                let mut density = self.density_mode;
                egui::ComboBox::from_id_salt("preferences-density")
                    .selected_text(density_label(density))
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut density,
                            DensityMode::Compact,
                            density_label(DensityMode::Compact),
                        );
                        ui.selectable_value(
                            &mut density,
                            DensityMode::Balanced,
                            density_label(DensityMode::Balanced),
                        );
                        ui.selectable_value(
                            &mut density,
                            DensityMode::Comfortable,
                            density_label(DensityMode::Comfortable),
                        );
                    });
                if density != self.density_mode {
                    self.density_mode = density;
                    crate::apply_theme(ctx, self.theme_mode, density);
                    crate::highlight::invalidate_layout_cache();
                    self.invalidate_file_layouts();
                    self.save_preferences();
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);
                ui.label(RichText::new(crate::i18n::tr("Idioma")).strong().size(12.5));
                ui.label(
                    RichText::new(crate::i18n::tr("Idioma de todos los textos e items de la interfaz.")).size(11.5),
                );
                ui.add_space(8.0);
                let mut language = self.language;
                egui::ComboBox::from_id_salt("preferences-language")
                    .selected_text(language.native_name())
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for option in Language::ALL {
                            ui.selectable_value(&mut language, option, option.native_name());
                        }
                    });
                if language != self.language {
                    self.language = language;
                    crate::i18n::set_language(language);
                    self.save_preferences();
                    ctx.request_repaint();
                }
            });

        ui.add_space(10.0);
        ui.label(
            RichText::new(
                crate::i18n::tr("El tema elegido se aplica al instante y se recordará al volver a abrir la aplicación."),
            )
            .weak()
            .size(10.5),
        );
    }

    pub(super) fn compare_folders_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let dark = ui.visuals().dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ui.visuals().widgets.noninteractive.bg_stroke.color;

        ui.heading(crate::i18n::tr("Comparar Carpetas"));
        ui.label(
            RichText::new(crate::i18n::tr("Apariencia del árbol de carpetas en los paneles izquierdo y derecho."))
                .weak()
                .size(11.0),
        );
        ui.add_space(12.0);

        Frame::none()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border))
            .rounding(4.0)
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(crate::i18n::tr("Elegir fuente del árbol")).strong().size(12.5));
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Elige una fuente instalada en este equipo. La vista previa usa el tamaño actual."),
                    )
                    .size(11.5),
                );
                ui.add_space(6.0);

                let selected_text = self
                    .tree_font_name
                    .clone()
                    .unwrap_or_else(|| crate::i18n::tr("Predeterminada").to_string());
                let mut choice_path = self.tree_font_path.clone();
                let mut choice_index = self.tree_font_index;
                let mut changed = false;

                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("tree-font-family")
                        .selected_text(selected_text)
                        .width(310.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(&mut choice_path, None, crate::i18n::tr("Predeterminada"))
                                .clicked()
                            {
                                choice_index = 0;
                                changed = true;
                            }
                            if let Some(fonts) = &self.font_choices {
                                for font in fonts {
                                    let path = font.path.to_string_lossy().to_string();
                                    let selected = choice_path.as_deref() == Some(path.as_str())
                                        && choice_index == font.index;
                                    let response = ui
                                        .selectable_label(selected, &font.name)
                                        .on_hover_text(font.path.display().to_string());
                                    if response.clicked() {
                                        choice_path = Some(path);
                                        choice_index = font.index;
                                        changed = true;
                                    }
                                }
                            }
                        });
                    if self.font_scanning {
                        ui.spinner();
                        ui.label(RichText::new(crate::i18n::tr("Buscando fuentes…")).weak().size(10.0));
                    } else if ui
                        .small_button(crate::i18n::tr("Volver a detectar"))
                        .on_hover_text(crate::i18n::tr("Vuelve a leer las fuentes instaladas en el sistema"))
                        .clicked()
                    {
                        self.restart_font_scan(ctx);
                    }
                });

                if self.font_scanning {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("Leyendo las fuentes del sistema. Puedes seguir usando la predeterminada."),
                        )
                        .weak()
                        .size(10.0),
                    );
                } else if self.font_choices.as_ref().is_some_and(Vec::is_empty) {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("No se detectaron fuentes instaladas; se usará la fuente predeterminada."),
                        )
                        .weak()
                        .size(10.0),
                    );
                }

                if changed {
                    let name = choice_path.as_ref().and_then(|path| {
                        self.font_choices.as_ref().and_then(|fonts| {
                            fonts
                                .iter()
                                .find(|font| {
                                    font.path.to_string_lossy() == path.as_str()
                                        && font.index == choice_index
                                })
                                .map(|font| font.name.clone())
                        })
                    });
                    self.apply_tree_font(ctx, choice_path, choice_index, name);
                }

                ui.add_space(10.0);
                ui.label(RichText::new(crate::i18n::tr("Vista previa")).strong().size(10.5));
                Frame::none()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(Stroke::new(1.0_f32, border))
                    .rounding(3.0)
                    .inner_margin(Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(crate::i18n::tr("Carpeta de ejemplo"))
                                .font(self.tree_font())
                                .color(ui.visuals().text_color()),
                        );
                        ui.label(
                            RichText::new("archivo-de-ejemplo.txt")
                                .font(self.tree_font())
                                .weak(),
                        );
                    });
            });

        ui.add_space(10.0);

        Frame::none()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border))
            .rounding(4.0)
            .inner_margin(Margin::symmetric(12.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(crate::i18n::tr("Tamaño de la fuente")).strong().size(12.5));
                ui.label(RichText::new(crate::i18n::tr("Se aplica al texto de las filas del árbol.")).size(11.5));
                ui.add_space(6.0);
                let mut size = self.tree_font_size;
                let response = ui.add(
                    Slider::new(&mut size, 8.0..=24.0)
                        .suffix(" pt")
                        .step_by(0.5)
                        .fixed_decimals(1),
                );
                if response.changed() {
                    self.tree_font_size = size.clamp(8.0, 24.0);
                }
                if response.drag_stopped() || (response.changed() && !response.dragged()) {
                    self.save_preferences();
                }
            });

        ui.add_space(8.0);
        ui.label(
            RichText::new(
                crate::i18n::tr("La fuente y el tamaño afectan a los dos paneles del comparador de carpetas y se guardan automáticamente."),
            )
            .weak()
            .size(10.5),
        );
    }
}
