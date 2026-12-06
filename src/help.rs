//! Ventana de ayuda: dos pestañas (atajos y acerca de), pensada para caber
//! dentro de la ventana principal sin sobrepasarla.
//!
//! Sigue la propuesta minimalista 07 pero en formato compacto: superficies
//! planas, tipografía sobria y sin ventanas encadenadas.

use crate::App;
use eframe::egui::{self, vec2, Align, Color32, Frame, Layout, Margin, RichText, Stroke, Ui};

const CARD_BG_DARK: Color32 = Color32::from_rgb(32, 35, 41);
const CARD_BG_LIGHT: Color32 = Color32::from_rgb(236, 238, 242);

/// Atajos de la tabla de comparación de carpetas.
const TABLE_KEYS: &[(&str, &str)] = &[
    ("F5", "Refrescar la comparación"),
    ("Ctrl+A", "Seleccionar todas las filas visibles"),
    ("Supr", "Borrar la selección"),
    ("Ctrl+D", "Diferencias de ambos lados"),
    ("Ctrl+Mayús+D", "Solo lo que existe en la izquierda"),
    ("Ctrl+Alt+D", "Solo lo que existe en la derecha"),
    ("Ctrl+Mayús+S", "Simular y aplicar sincronización"),
    ("Ctrl+F", "Buscar en ambos paneles"),
    ("Clic / Ctrl+clic / Mayús+clic", "Seleccionar / añadir / rango"),
    ("Doble clic", "Abrir el archivo en otra pestaña"),
    ("Clic derecho", "Acciones del lado pulsado"),
    ("Enter", "Aceptar en los diálogos"),
    ("Escape", "Cerrar los diálogos"),
];

/// Atajos del editor de archivos y de la vista de diferencias.
const EDITOR_KEYS: &[(&str, &str)] = &[
    ("Ctrl+Z", "Deshacer la última edición o fusión"),
    ("Ctrl+Y / Ctrl+Mayús+Z", "Rehacer"),
    ("Ctrl+C / Ctrl+X / Ctrl+V", "Copiar, cortar y pegar texto"),
    ("Ctrl+A", "Seleccionar todo el texto del panel"),
    ("Intro / Retroceso", "Editar el texto como en un editor"),
    ("F4 / Alt+↑", "Siguiente diferencia"),
    ("Mayús+F4 / Alt+↓", "Diferencia anterior"),
    ("Ctrl+F", "Buscar texto"),
    ("F3 / Mayús+F3", "Siguiente / anterior coincidencia"),
    ("Ctrl+G", "Ir a una línea"),
    ("Ctrl+S", "Guardar cambios del lado activo"),
    ("Flechas / Inicio / Fin", "Mover el cursor de texto"),
    ("Ctrl+Inicio / Ctrl+Fin", "Al principio / final del archivo"),
    ("Ctrl+Flechas", "Mover el cursor por palabras"),
    ("Mayús+Flechas", "Seleccionar texto"),
    ("RePág / AvPág", "Desplazar el texto una página"),
    ("Doble clic", "Seleccionar la palabra bajo el cursor"),
    ("Escape", "Contraer la selección de texto"),
];

/// Atajos de la paleta de comandos opcional.
const PALETTE_KEYS: &[(&str, &str)] = &[
    ("Ctrl K", "abrir buscar o ejecutar"),
    ("↑ ↓ / Enter", "moverse / abrir"),
    ("Esc", "cerrar"),
];

impl App {
    /// Ventana de ayuda con pestañas de atajos y de «acerca de».
    pub fn help_window(&mut self, ctx: &egui::Context) {
        if !self.show_help {
            return;
        }
        // Tamaño contenido dentro de la ventana principal.
        let screen = ctx.screen_rect().size();
        let w = (screen.x * 0.72).clamp(560.0, 780.0);
        let h = (screen.y * 0.80).clamp(380.0, 600.0);

        let mut open = true;
        let mut closed = false;
        let mut tab = self.help_tab.min(1);
        egui::Window::new("Ayuda")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([w, h])
            .min_width(540.0)
            .min_height(340.0)
            .max_width((screen.x * 0.92).max(560.0))
            .max_height((screen.y * 0.90).max(360.0))
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                if draw_help(ui, &mut tab) {
                    closed = true;
                }
            });
        self.help_tab = tab;
        // Escape cierra la ayuda y devuelve el foco a la tabla.
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if !open || esc || closed {
            self.show_help = false;
        }
    }
}

fn draw_help(ui: &mut Ui, tab: &mut usize) -> bool {
    let dark = ui.visuals().dark_mode;
    let mut close = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Ayuda").strong().size(18.0));
        ui.label(
            RichText::new("atajos y acerca de, en una sola ventana")
                .weak()
                .size(11.5),
        );
    });
    ui.add_space(4.0);
    // Pestañas.
    ui.horizontal(|ui| {
        ui.selectable_value(tab, 0, "Atajos de teclado");
        ui.selectable_value(tab, 1, "Acerca de Mirror Mirror");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let count = if *tab == 0 {
                TABLE_KEYS.len() + EDITOR_KEYS.len()
            } else {
                0
            };
            if count > 0 {
                ui.label(RichText::new(format!("{count} atajos")).weak().size(10.5));
            }
        });
    });
    ui.separator();
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if *tab == 0 {
                ui.columns(2, |cols| {
                    keys_section(&mut cols[0], "CARPETAS Y TABLA", TABLE_KEYS, dark, "keys_tabla");
                    keys_section(&mut cols[1], "ARCHIVOS Y EDITOR", EDITOR_KEYS, dark, "keys_editor");
                });
            } else {
                about_tab(ui, dark);
            }
        });

    ui.add_space(4.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(
                "Los atajos se pueden consultar sin cerrar la comparación: el foco vuelve a la tabla al cerrar.",
            )
            .weak()
            .size(10.5),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Cerrar  Esc").clicked() {
                close = true;
            }
        });
    });
    close
}

fn keys_section(
    ui: &mut Ui,
    title: &str,
    keys: &[(&str, &str)],
    dark: bool,
    id: &str,
) {
    section_header(ui, title, keys.len());
    ui.add_space(3.0);
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([14.0, 5.0])
        .show(ui, |ui| {
            for (k, v) in keys {
                key_cell(ui, k, dark);
                ui.label(RichText::new(*v).size(11.5));
                ui.end_row();
            }
        });
}

fn about_tab(ui: &mut Ui, dark: bool) {
    section_header(ui, "ACERCA DE", 0);
    ui.add_space(3.0);
    let card_bg = if dark { CARD_BG_DARK } else { CARD_BG_LIGHT };
    frame_card(ui, card_bg, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "M",
                egui::FontId::proportional(14.0),
                Color32::WHITE,
            );
            ui.vertical(|ui| {
                ui.label(RichText::new("Mirror Mirror").strong().size(13.5));
                ui.label(
                    RichText::new(format!(
                        "Versión {} · Licencia MIT",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .weak()
                    .size(10.5),
                );
            });
        });
        ui.add_space(5.0);
        ui.label(
            RichText::new(
                "Comparador de carpetas, archivos y servidores remotos (SFTP/FTP), con ramas de git, sesiones guardadas y fusión de diferencias.",
            )
            .size(11.5),
        );
        ui.add_space(5.0);
        ui.label(
            RichText::new("Datos  sessions.json · sites.json · llavero del sistema")
                .weak()
                .size(10.5),
        );
        ui.label(
            RichText::new("La carpeta de datos conserva el nombre «cotejo» por compatibilidad.")
                .weak()
                .size(10.5),
        );
        ui.add_space(3.0);
        ui.label(
            RichText::new("No se recopila nada: todo queda en tu equipo.")
                .weak()
                .size(10.5),
        );
    });

    ui.add_space(12.0);
    ui.columns(2, |cols| {
        section_header(&mut cols[0], "FLUJO RECOMENDADO", 0);
        cols[0].add_space(3.0);
        for (n, txt) in [
            "Elige carpeta o sitio a cada lado",
            "Compara y revisa la tabla",
            "Abre las diferencias que importen",
            "Sincroniza con la simulación previa",
        ]
        .iter()
        .enumerate()
        {
            cols[0].horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{}", n + 1))
                        .strong()
                        .size(10.5)
                        .color(ui.visuals().selection.bg_fill),
                );
                ui.label(RichText::new(*txt).size(11.5));
            });
        }

        section_header(&mut cols[1], "CONSEJOS", 0);
        cols[1].add_space(3.0);
        for (k, v) in [
            ("Ctrl+F", "filtra la tabla y el árbol a la vez"),
            ("Ctrl+Mayús+S", "siempre simula antes de escribir"),
            ("Doble clic", "abre el archivo en su propia pestaña"),
        ] {
            cols[1].horizontal(|ui| {
                key_cell(ui, k, dark);
                ui.label(RichText::new(v).size(11.5));
            });
        }

        cols[1].add_space(10.0);
        cols[1].horizontal(|ui| {
            section_header(ui, "PALETA · OPCIONAL", 0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("propuesta").weak().size(10.0));
            });
        });
        cols[1].add_space(3.0);
        for (k, v) in PALETTE_KEYS {
            cols[1].horizontal(|ui| {
                key_cell(ui, k, dark);
                ui.label(RichText::new(*v).size(11.5));
            });
        }
        cols[1].add_space(2.0);
        cols[1].label(
            RichText::new("No sustituye ningún atajo actual.")
                .weak()
                .size(10.5),
        );
    });
}

fn key_cell(ui: &mut Ui, key: &str, dark: bool) {
    let col = if dark {
        Color32::from_rgb(146, 176, 216)
    } else {
        Color32::from_rgb(44, 92, 146)
    };
    ui.add_sized(
        [150.0, 16.0],
        egui::Label::new(RichText::new(key).monospace().size(10.5).color(col)).truncate(),
    );
}

fn section_header(ui: &mut Ui, title: &str, count: usize) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .strong()
                .size(9.5)
                .color(ui.visuals().weak_text_color()),
        );
        if count > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{count}")).weak().size(10.0));
            });
        }
    });
}

fn frame_card(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui)) {
    Frame::none()
        .fill(fill)
        .stroke(Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .rounding(0.0)
        .inner_margin(Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}
