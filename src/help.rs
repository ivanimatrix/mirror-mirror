//! Ventana de información general: pestañas de atajos de teclado y acerca de la app.
//!
//! Diseñada acorde a la vista de especificación (`InformacionGeneral.png`):
//! cabecera limpia, navegación por pestañas con indicador subrayado, badges de
//! teclas redondeados con bordes y tarjeta de consejos.

use crate::App;
use eframe::egui::{self, vec2, Align, Frame, Layout, Margin, RichText, Stroke, Ui};

/// Atajos de la tabla de comparación de carpetas y gestión de sesiones.
const TABLE_KEYS: &[(&str, &str)] = &[
    ("F5", "Volver a comparar"),
    ("F6", "Intercambiar lados"),
    ("F2", "Renombrar sesión"),
    ("Ctrl+F", "Buscar en los archivos"),
    ("Ctrl+H", "Abrir exclusiones"),
    ("Ctrl+,", "Abrir preferencias"),
    ("Ctrl+O", "Abrir sesión"),
    ("Ctrl+S", "Guardar sesión"),
    ("Supr", "Eliminar elemento seleccionado"),
];

/// Atajos del editor de archivos y de la vista de diferencias.
const EDITOR_KEYS: &[(&str, &str)] = &[
    ("F7", "Siguiente diferencia"),
    ("Shift+F7", "Diferencia anterior"),
    ("F8", "Sincronizar desplazamiento"),
    ("Ctrl+Space", "Alternar ajuste de línea"),
    ("Ctrl+Shift+C", "Copiar ruta relativa"),
    ("Alt+← / →", "Navegar por el historial"),
    ("Ctrl+E", "Exportar informe"),
    ("F1", "Abrir esta ayuda"),
    ("Esc", "Cerrar ventana o diálogo"),
];

impl App {
    /// Ventana de ayuda con pestañas de atajos y de «acerca de».
    pub fn help_window(&mut self, ctx: &egui::Context) {
        if !self.show_help {
            return;
        }

        let mut open = true;
        let mut closed = false;
        let mut tab = self.help_tab.min(1);
        let palette = crate::ui::palette_for(ctx);

        crate::app::show_ide_modal(
            ctx,
            &palette,
            "help-window",
            "Información General",
            egui::vec2(760.0, 520.0),
            &mut open,
            |ui| {
                if draw_help(ui, &palette, &mut tab) {
                    closed = true;
                }
            },
        );
        self.help_tab = tab;

        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if !open || esc || closed {
            self.show_help = false;
        }
    }
}

fn draw_help(ui: &mut Ui, palette: &crate::ui::ThemePalette, tab: &mut usize) -> bool {
    let mut close = false;

    // --- Pestañas superiores (Atajos | Sobre la app) ---
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 24.0;

        let atajos_active = *tab == 0;
        let atajos_resp = ui.add(
            egui::Button::new(
                RichText::new("Atajos")
                    .strong()
                    .size(13.0)
                    .color(if atajos_active {
                        palette.accent
                    } else {
                        palette.text_secondary
                    }),
            )
            .frame(false),
        );
        if atajos_resp.clicked() {
            *tab = 0;
        }
        if atajos_active {
            let rect = atajos_resp.rect;
            let line_y = rect.bottom() + 4.0;
            ui.painter()
                .hline(rect.x_range(), line_y, Stroke::new(2.5_f32, palette.accent));
        }

        let about_active = *tab == 1;
        let about_resp = ui.add(
            egui::Button::new(
                RichText::new("Sobre la app")
                    .size(13.0)
                    .color(if about_active {
                        palette.accent
                    } else {
                        palette.text_secondary
                    }),
            )
            .frame(false),
        );
        if about_resp.clicked() {
            *tab = 1;
        }
        if about_active {
            let rect = about_resp.rect;
            let line_y = rect.bottom() + 4.0;
            ui.painter()
                .hline(rect.x_range(), line_y, Stroke::new(2.5_f32, palette.accent));
        }
    });

    let tab_sep_y = ui.cursor().top() + 4.0;
    ui.painter().hline(
        ui.max_rect().x_range(),
        tab_sep_y,
        Stroke::new(1.0_f32, palette.border_subtle),
    );
    ui.add_space(14.0);

    // --- Contenido de la pestaña ---
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(350.0)
        .show(ui, |ui| {
            if *tab == 0 {
                ui.columns(2, |cols| {
                    shortcuts_column(
                        &mut cols[0],
                        palette,
                        "Carpetas y tabla",
                        "Navegación y gestión de sesiones",
                        TABLE_KEYS,
                        "table_keys_grid",
                    );
                    shortcuts_column(
                        &mut cols[1],
                        palette,
                        "Archivos y editor",
                        "Visor de diferencias y navegación",
                        EDITOR_KEYS,
                        "editor_keys_grid",
                    );
                });
            } else {
                about_content(ui, palette);
            }
        });

    ui.add_space(12.0);

    // --- Tarjeta de Consejo Inferior ---
    egui::Frame::none()
        .fill(palette.bg_chrome)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .rounding(egui::Rounding::same(6.0))
        .inner_margin(Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                crate::icons::paint_icon(
                    ui.painter(),
                    icon_rect,
                    crate::icons::Icon::Info,
                    palette.accent,
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Consejo: pulsa F1 en cualquier ventana para abrir esta ayuda.")
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                    ui.label(
                        RichText::new("Los atajos también están disponibles desde el menú Ayuda.")
                            .size(11.5)
                            .color(palette.text_muted),
                    );
                });
            });
        });

    ui.add_space(14.0);

    // --- Botón Cerrar (Esc) ---
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = egui::Button::new(
                RichText::new("Cerrar (Esc)")
                    .size(12.0)
                    .color(palette.text_primary),
            )
            .fill(palette.bg_modal)
            .stroke(Stroke::new(1.0_f32, palette.border_strong))
            .rounding(egui::Rounding::same(4.0));
            if ui.add(btn).clicked() {
                close = true;
            }
        });
    });

    close
}

fn shortcuts_column(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    title: &str,
    subtitle: &str,
    keys: &[(&str, &str)],
    grid_id: &str,
) {
    ui.label(
        RichText::new(title)
            .strong()
            .size(13.5)
            .color(palette.text_primary),
    );
    ui.label(
        RichText::new(subtitle)
            .size(11.0)
            .color(palette.text_muted),
    );
    ui.add_space(10.0);

    egui::Grid::new(grid_id)
        .num_columns(2)
        .spacing([14.0, 8.0])
        .show(ui, |ui| {
            for (key, desc) in keys {
                key_badge(ui, palette, key);
                ui.horizontal(|ui| {
                    ui.set_min_height(22.0);
                    ui.label(
                        RichText::new(*desc)
                            .size(12.0)
                            .color(palette.text_primary),
                    );
                });
                ui.end_row();
            }
        });
}

fn key_badge(ui: &mut Ui, palette: &crate::ui::ThemePalette, key: &str) {
    Frame::none()
        .fill(palette.bg_chrome)
        .stroke(Stroke::new(1.0_f32, palette.border_strong))
        .rounding(egui::Rounding::same(4.0))
        .inner_margin(Margin::symmetric(8.0, 3.5))
        .show(ui, |ui| {
            ui.set_min_width(34.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(key)
                        .size(11.5)
                        .color(palette.text_primary),
                );
            });
        });
}

fn about_content(ui: &mut Ui, palette: &crate::ui::ThemePalette) {
    Frame::none()
        .fill(palette.bg_chrome)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .rounding(egui::Rounding::same(6.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    rect,
                    egui::Rounding::same(4.0),
                    palette.accent,
                );
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "M",
                    egui::FontId::proportional(15.0),
                    palette.accent_text,
                );
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Mirror Mirror")
                            .strong()
                            .size(14.0)
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Versión {} · Licencia MIT",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(11.0)
                        .color(palette.text_muted),
                    );
                });
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Comparador open-source de carpetas, archivos, ramas Git, servidores SFTP/FTP y bases de datos relacionales.",
                )
                .size(12.0)
                .color(palette.text_secondary),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Repositorio: ")
                        .size(11.5)
                        .color(palette.text_muted),
                );
                ui.hyperlink_to(
                    "github.com/ivanimatrix/mirror-mirror",
                    "https://github.com/ivanimatrix/mirror-mirror",
                );
            });
        });
}
