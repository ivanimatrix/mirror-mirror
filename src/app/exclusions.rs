#![allow(unused_imports)]
use crate::workspace::{DiffExclusion, ExclusionKind};
use crate::*;
use eframe::egui::{self, vec2, Align, Align2, Layout, RichText, Ui};

impl App {
    /// Ventana unificada para editar exclusiones de texto y exclusiones basadas en diferencias.
    pub(crate) fn text_exclusions_window(&mut self, ctx: &egui::Context) {
        if !self.text_exclusions_open {
            return;
        }
        let mut open = self.text_exclusions_open;
        let mut apply = false;

        let excl_l = crate::scan::parse_text_exclusions(&self.text_exclusions_l);
        let excl_r = crate::scan::parse_text_exclusions(&self.text_exclusions_r);

        // Acciones para añadir/eliminar reglas de diff exclusions
        let mut add_l = false;
        let mut add_r = false;
        let mut remove_l_indices: Vec<usize> = Vec::new();
        let mut remove_r_indices: Vec<usize> = Vec::new();
        let mut clear_all_l = false;
        let mut clear_all_r = false;
        let mut restore_paths: Vec<std::path::PathBuf> = Vec::new();
        let excluded_path_list: Vec<std::path::PathBuf> =
            self.excluded_paths.iter().cloned().collect();

        let diff_count_l = self.diff_exclusions_l.len();
        let diff_count_r = self.diff_exclusions_r.len();

        let palette = crate::ui::palette_for(ctx);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "exclusiones",
            crate::i18n::tr("Exclusiones"),
            vec2(700.0, 600.0),
            &mut open,
            |ui_container| {
                // El contenido se desplaza entre el header y el footer
                egui::ScrollArea::vertical()
                    .id_salt("exclusions-scroll")
                    .auto_shrink([false, false])
                    .show(ui_container, |ui| {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(crate::i18n::tr("Configura exclusiones para omitir archivos en la comparación cuando solo difieren en elementos específicos."))
                                .weak()
                                .size(12.0),
                        );
                        ui.add_space(12.0);

                        // ── Sección 1: Exclusiones de texto (simples) ──
                        ui.heading(crate::i18n::tr("1. Exclusiones de texto (simples)"));
                        ui.label(
                            RichText::new(crate::i18n::tr("Oculta archivos cuya única diferencia de contenido sean estos textos (uno por línea, literal)."))
                                .weak()
                                .size(11.5),
                        );
                        ui.add_space(8.0);

                        ui.columns(2, |c| {
                            // Columna Izquierda
                            c[0].label(RichText::new(crate::i18n::tr("Izquierda")).strong());
                            c[0].add(
                                egui::TextEdit::multiline(&mut self.text_exclusions_l)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(4)
                                    .hint_text(crate::i18n::tr("p. ej. fecha de compilación")),
                            );
                            c[0].horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button(crate::i18n::tr("Limpiar")).clicked() {
                                        self.text_exclusions_l.clear();
                                    }
                                    ui.label(match excl_l.len() {
                                        0 => crate::i18n::tr("0 textos").to_string(),
                                        1 => crate::i18n::tr("1 texto").to_string(),
                                        n => crate::trf!("{n} textos", n = n),
                                    });
                                });
                            });

                            // Columna Derecha
                            c[1].label(RichText::new(crate::i18n::tr("Derecha")).strong());
                            c[1].add(
                                egui::TextEdit::multiline(&mut self.text_exclusions_r)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(4)
                                    .hint_text(crate::i18n::tr("p. ej. fecha de compilación")),
                            );
                            c[1].horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.small_button(crate::i18n::tr("Limpiar")).clicked() {
                                        self.text_exclusions_r.clear();
                                    }
                                    ui.label(match excl_r.len() {
                                        0 => crate::i18n::tr("0 textos").to_string(),
                                        1 => crate::i18n::tr("1 texto").to_string(),
                                        n => crate::trf!("{n} textos", n = n),
                                    });
                                });
                            });
                        });

                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // ── Sección 2: Exclusiones por diferencias (avanzadas) ──
                        ui.heading(crate::i18n::tr("2. Exclusiones por diferencias (avanzadas)"));
                        ui.label(
                            RichText::new(crate::i18n::tr("Excluye un archivo si TODOS sus bloques de diferencia en un panel coinciden con los criterios (Literal o Expresión Regular)."))
                                .weak()
                                .size(11.5),
                        );
                        ui.add_space(8.0);

                        ui.columns(2, |c| {
                            // ── Panel Izquierdo ──
                            {
                                let col = &mut c[0];
                                col.label(RichText::new(crate::i18n::tr("Criterios Izquierda")).strong());
                                col.add_space(4.0);

                                for (i, rule) in self.diff_exclusions_l.iter_mut().enumerate() {
                                    let is_regex = matches!(rule.kind, ExclusionKind::Regex);
                                    col.horizontal(|ui| {
                                        if ui.selectable_label(!is_regex, crate::i18n::tr("Literal")).clicked() {
                                            rule.kind = ExclusionKind::Literal;
                                        }
                                        if ui.selectable_label(is_regex, crate::i18n::tr("Regex")).clicked() {
                                            rule.kind = ExclusionKind::Regex;
                                        }
                                        let field_w = ui.available_width()
                                            - ui.spacing().item_spacing.x * 3.0
                                            - 24.0; // ancho del botón ×
                                        ui.add(
                                            egui::TextEdit::singleline(&mut rule.pattern)
                                                .desired_width(field_w.max(60.0))
                                                .hint_text(if is_regex { "^version: .*" } else { crate::i18n::tr("patrón") }),
                                        );
                                        if ui.small_button("×").clicked() {
                                            remove_l_indices.push(i);
                                        }
                                    });
                                }

                                // Botones al pie de columna
                                col.add_space(4.0);
                                col.horizontal(|ui| {
                                    let btn_w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                                    if ui
                                        .add_sized([btn_w, 22.0], egui::Button::new(crate::i18n::tr("+ Añadir criterio")))
                                        .clicked()
                                    {
                                        add_l = true;
                                    }
                                    if diff_count_l != 0 {
                                        if ui
                                            .add_sized([btn_w, 22.0], egui::Button::new(crate::i18n::tr("Limpiar todos")))
                                            .clicked()
                                        {
                                            clear_all_l = true;
                                        }
                                    } else {
                                        // Botón gris cuando no hay criterios
                                        ui.add_sized([btn_w, 22.0], egui::Button::new(crate::i18n::tr("Limpiar todos"))).on_hover_text(crate::i18n::tr("Sin criterios que limpiar"));
                                    }
                                });
                            }

                            // ── Panel Derecho ──
                            {
                                let col = &mut c[1];
                                col.label(RichText::new(crate::i18n::tr("Criterios Derecha")).strong());
                                col.add_space(4.0);

                                for (i, rule) in self.diff_exclusions_r.iter_mut().enumerate() {
                                    let is_regex = matches!(rule.kind, ExclusionKind::Regex);
                                    col.horizontal(|ui| {
                                        if ui.selectable_label(!is_regex, crate::i18n::tr("Literal")).clicked() {
                                            rule.kind = ExclusionKind::Literal;
                                        }
                                        if ui.selectable_label(is_regex, crate::i18n::tr("Regex")).clicked() {
                                            rule.kind = ExclusionKind::Regex;
                                        }
                                        let field_w = ui.available_width()
                                            - ui.spacing().item_spacing.x * 3.0
                                            - 24.0; // ancho del botón ×
                                        ui.add(
                                            egui::TextEdit::singleline(&mut rule.pattern)
                                                .desired_width(field_w.max(60.0))
                                                .hint_text(if is_regex { "^version: .*" } else { crate::i18n::tr("patrón") }),
                                        );
                                        if ui.small_button("×").clicked() {
                                            remove_r_indices.push(i);
                                        }
                                    });
                                }

                                // Botones al pie de columna
                                col.add_space(4.0);
                                col.horizontal(|ui| {
                                    let btn_w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                                    if ui
                                        .add_sized([btn_w, 22.0], egui::Button::new(crate::i18n::tr("+ Añadir criterio")))
                                        .clicked()
                                    {
                                        add_r = true;
                                    }
                                    if diff_count_r != 0 {
                                        if ui
                                            .add_sized([btn_w, 22.0], egui::Button::new(crate::i18n::tr("Limpiar todos")))
                                            .clicked()
                                        {
                                            clear_all_r = true;
                                        }
                                    } else {
                                        // Botón gris cuando no hay criterios
                                        ui.add_sized([btn_w, 22.0], egui::Button::new(crate::i18n::tr("Limpiar todos"))).on_hover_text(crate::i18n::tr("Sin criterios que limpiar"));
                                    }
                                });
                            }
                        });

                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // ── Sección 3: Rutas excluidas manualmente ──
                        ui.heading(crate::i18n::tr("3. Rutas excluidas en esta comparación"));
                        ui.label(
                            RichText::new(crate::i18n::tr("Archivos y carpetas ocultos de ambos paneles desde el menú contextual. No se borran del disco."))
                                .weak()
                                .size(11.5),
                        );
                        ui.add_space(6.0);
                        if excluded_path_list.is_empty() {
                            ui.label(
                                RichText::new(crate::i18n::tr("No hay rutas excluidas manualmente."))
                                    .weak()
                                    .size(12.0),
                            );
                        } else {
                            for path in &excluded_path_list {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(path.display().to_string())
                                            .monospace()
                                            .size(11.5),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .small_button(crate::i18n::tr("Incluir de nuevo"))
                                            .on_hover_text(crate::i18n::tr("Vuelve a mostrar este elemento en ambos paneles sin recomparar"))
                                            .clicked()
                                        {
                                            restore_paths.push(path.clone());
                                        }
                                    });
                                });
                            }
                        }

                        ui.add_space(12.0);
                    });

                // ── Pie: acción principal y total de exclusiones ──
                let total_excl = excl_l.len()
                    + excl_r.len()
                    + self.diff_exclusions_l.len()
                    + self.diff_exclusions_r.len()
                    + self.excluded_paths.len();
                ide_modal_footer(ui_container, &palette, |ui| {
                    ui.label(match total_excl {
                        0 => crate::i18n::tr("Total: 0 exclusiones activas").to_string(),
                        1 => crate::i18n::tr("Total: 1 exclusión activa").to_string(),
                        n => crate::trf!("Total: {n} exclusiones activas", n = n),
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui_primary_button(ui, &palette, crate::i18n::tr("Aplicar y comparar"), !apply).clicked() {
                            apply = true;
                        }
                    });
                });
            },
        );

        // Aplicar cambios a exclusiones
        // Remover índices de atrás hacia adelante (evita invalidar índices)
        for i in remove_l_indices.iter().rev() {
            if *i < self.diff_exclusions_l.len() {
                self.diff_exclusions_l.remove(*i);
            }
        }
        for i in remove_r_indices.iter().rev() {
            if *i < self.diff_exclusions_r.len() {
                self.diff_exclusions_r.remove(*i);
            }
        }
        if add_l {
            self.diff_exclusions_l.push(DiffExclusion {
                pattern: String::new(),
                kind: ExclusionKind::Literal,
            });
        }
        if add_r {
            self.diff_exclusions_r.push(DiffExclusion {
                pattern: String::new(),
                kind: ExclusionKind::Literal,
            });
        }
        if clear_all_l {
            self.diff_exclusions_l.clear();
        }
        if clear_all_r {
            self.diff_exclusions_r.clear();
        }

        if !restore_paths.is_empty() {
            self.unexclude_paths(restore_paths);
        }

        // Manejar efectos lateral de la ventana
        if !open {
            self.text_exclusions_open = false;
        }
        if apply {
            self.refresh(ctx);
        }
    }
}
