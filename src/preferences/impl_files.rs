use super::*;
impl App {
    pub(super) fn compare_files_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let dark = ui.visuals().dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ui.visuals().widgets.noninteractive.bg_stroke.color;

        ui.heading(crate::i18n::tr("Comparar archivos"));
        ui.label(
            RichText::new(crate::i18n::tr("Apariencia del texto en la vista de comparación de archivos."))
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
                ui.label(RichText::new(crate::i18n::tr("Elegir fuente de los archivos")).strong().size(12.5));
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Elige una fuente monoespaciada instalada en este equipo. La vista previa usa el tamaño actual."),
                    )
                    .size(11.5),
                );
                ui.add_space(6.0);

                let selected_text = self
                    .file_font_name
                    .clone()
                    .unwrap_or_else(|| crate::i18n::tr("Predeterminada").to_string());
                let mut choice_path = self.file_font_path.clone();
                let mut choice_index = self.file_font_index;
                let mut changed = false;

                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("file-font-family")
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
                                for font in fonts.iter().filter(|font| font.monospace) {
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
                } else if self
                    .font_choices
                    .as_ref()
                    .is_some_and(|fonts| !fonts.iter().any(|font| font.monospace))
                {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("No se detectaron fuentes monoespaciadas; se usará la fuente predeterminada."),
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
                    self.apply_file_font(ctx, choice_path, choice_index, name);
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
                            RichText::new("fn main() {")
                                .font(self.file_font())
                                .color(ui.visuals().text_color()),
                        );
                        ui.label(
                            RichText::new("    println!(\"Hola, mundo\");")
                                .font(self.file_font())
                                .weak(),
                        );
                        ui.label(
                            RichText::new("}")
                                .font(self.file_font())
                                .color(ui.visuals().text_color()),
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
                ui.label(
                    RichText::new(crate::i18n::tr("Se aplica al texto de la comparación de archivos.")).size(11.5),
                );
                ui.add_space(6.0);
                let mut size = self.file_font_size;
                let response = ui.add(
                    Slider::new(&mut size, 8.0..=24.0)
                        .suffix(" pt")
                        .step_by(0.5)
                        .fixed_decimals(1),
                );
                if response.changed() {
                    self.file_font_size = size.clamp(8.0, 24.0);
                    self.invalidate_file_layouts();
                }
                if response.drag_stopped() || (response.changed() && !response.dragged()) {
                    self.save_preferences();
                }
            });

        ui.add_space(8.0);
        ui.label(
            RichText::new(
                crate::i18n::tr("La fuente y el tamaño afectan al texto de la vista de comparación de archivos y se guardan automáticamente."),
            )
            .weak()
            .size(10.5),
        );
    }
}
