//! Preferencias de la aplicación: tema, fuente del árbol y su persistencia.

use crate::profiles;
use crate::App;
use eframe::egui::{
    self, vec2, Align, Align2, Color32, Frame, Layout, Margin, RichText, Slider, Stroke, Ui,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{channel, TryRecvError};
use walkdir::WalkDir;

/// Preferencias persistentes de la aplicación.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preferences {
    /// Tema oscuro (true) o claro (false).
    #[serde(default = "default_dark")]
    pub dark: bool,
    /// Ruta del archivo de la fuente elegida para el árbol de carpetas.
    #[serde(default)]
    pub tree_font_path: Option<String>,
    /// Nombre visible de la fuente elegida.
    #[serde(default)]
    pub tree_font_name: Option<String>,
    /// Índice de la cara dentro del archivo (para colecciones .ttc).
    #[serde(default)]
    pub tree_font_index: u32,
    /// Tamaño en puntos de la fuente del árbol.
    #[serde(default = "default_tree_font_size")]
    pub tree_font_size: f32,
    /// Ruta del archivo de la fuente elegida para comparar archivos.
    #[serde(default)]
    pub file_font_path: Option<String>,
    /// Nombre visible de la fuente elegida para comparar archivos.
    #[serde(default)]
    pub file_font_name: Option<String>,
    /// Índice de la cara dentro del archivo de la fuente de archivos.
    #[serde(default)]
    pub file_font_index: u32,
    /// Tamaño en puntos de la fuente de la comparación de archivos.
    #[serde(default = "default_file_font_size")]
    pub file_font_size: f32,
}

fn default_dark() -> bool {
    true
}

fn default_tree_font_size() -> f32 {
    13.0
}

fn default_file_font_size() -> f32 {
    13.0
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            dark: default_dark(),
            tree_font_path: None,
            tree_font_name: None,
            tree_font_index: 0,
            tree_font_size: default_tree_font_size(),
            file_font_path: None,
            file_font_name: None,
            file_font_index: 0,
            file_font_size: default_file_font_size(),
        }
    }
}

/// Fuente detectada en el sistema.
#[derive(Clone, Debug)]
pub(crate) struct SystemFont {
    pub name: String,
    pub path: PathBuf,
    pub index: u32,
    /// La comparación de archivos necesita una fuente monoespaciada.
    pub monospace: bool,
}

fn preferences_file() -> Option<PathBuf> {
    profiles::config_dir().map(|dir| dir.join("preferences.json"))
}

impl Preferences {
    /// Carga las preferencias guardadas o devuelve las de por defecto.
    pub fn load() -> Self {
        preferences_file()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Guarda las preferencias en la carpeta de configuración.
    pub fn save(&self) -> Result<(), String> {
        let path = preferences_file()
            .ok_or_else(|| "no se encontró la carpeta de configuración".to_string())?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())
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
        egui::Window::new("Preferencias")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size([720.0, 500.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let body_height = (ui.available_height() - 38.0).max(220.0);
                ui.horizontal_top(|ui| {
                    // Panel izquierdo: listado de secciones.
                    ui.allocate_ui_with_layout(
                        vec2(198.0, body_height),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.label(RichText::new("Secciones").strong().size(11.0));
                            ui.add_space(6.0);
                            if ui
                                .selectable_label(self.preferences_section == 0, "General")
                                .clicked()
                            {
                                self.preferences_section = 0;
                            }
                            if ui
                                .selectable_label(
                                    self.preferences_section == 1,
                                    "Comparar Carpetas",
                                )
                                .clicked()
                            {
                                self.preferences_section = 1;
                            }
                            if ui
                                .selectable_label(
                                    self.preferences_section == 2,
                                    "Comparar archivos",
                                )
                                .clicked()
                            {
                                self.preferences_section = 2;
                            }
                            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Mirror Mirror {}",
                                        env!("CARGO_PKG_VERSION")
                                    ))
                                    .weak()
                                    .size(10.0),
                                );
                                ui.label(
                                    RichText::new("Las preferencias se guardan solas.")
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
                        if ui.button("Cerrar").clicked() {
                            close = true;
                        }
                    });
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if !open || close {
            self.show_preferences = false;
        }
    }

    fn general_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let dark = ui.visuals().dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ui.visuals().widgets.noninteractive.bg_stroke.color;

        ui.heading("General");
        ui.label(
            RichText::new("Apariencia y opciones básicas de la aplicación.")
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
                ui.label(RichText::new("Apariencia").strong().size(12.5));
                ui.label(RichText::new("Selecciona el tema de la aplicación.").size(11.5));
                ui.add_space(8.0);
                let mut selected = self.dark;
                ui.horizontal(|ui| {
                    ui.radio_value(&mut selected, false, "Claro");
                    ui.add_space(14.0);
                    ui.radio_value(&mut selected, true, "Oscuro");
                });
                if selected != self.dark {
                    self.dark = selected;
                    crate::apply_style(ctx, selected);
                    self.save_preferences();
                }
            });

        ui.add_space(10.0);
        ui.label(
            RichText::new(
                "El tema elegido se aplica al instante y se recordará al volver a abrir la aplicación.",
            )
            .weak()
            .size(10.5),
        );
    }

    fn compare_folders_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let dark = ui.visuals().dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ui.visuals().widgets.noninteractive.bg_stroke.color;

        ui.heading("Comparar Carpetas");
        ui.label(
            RichText::new("Apariencia del árbol de carpetas en los paneles izquierdo y derecho.")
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
                ui.label(RichText::new("Elegir fuente del árbol").strong().size(12.5));
                ui.label(
                    RichText::new(
                        "Elige una fuente instalada en este equipo. La vista previa usa el tamaño actual.",
                    )
                    .size(11.5),
                );
                ui.add_space(6.0);

                let selected_text = self
                    .tree_font_name
                    .clone()
                    .unwrap_or_else(|| "Predeterminada".to_string());
                let mut choice_path = self.tree_font_path.clone();
                let mut choice_index = self.tree_font_index;
                let mut changed = false;

                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("tree-font-family")
                        .selected_text(selected_text)
                        .width(310.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(&mut choice_path, None, "Predeterminada")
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
                        ui.label(RichText::new("Buscando fuentes…").weak().size(10.0));
                    } else if ui
                        .small_button("Volver a detectar")
                        .on_hover_text("Vuelve a leer las fuentes instaladas en el sistema")
                        .clicked()
                    {
                        self.restart_font_scan(ctx);
                    }
                });

                if self.font_scanning {
                    ui.label(
                        RichText::new(
                            "Leyendo las fuentes del sistema. Puedes seguir usando la predeterminada.",
                        )
                        .weak()
                        .size(10.0),
                    );
                } else if self.font_choices.as_ref().is_some_and(Vec::is_empty) {
                    ui.label(
                        RichText::new(
                            "No se detectaron fuentes instaladas; se usará la fuente predeterminada.",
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
                ui.label(RichText::new("Vista previa").strong().size(10.5));
                Frame::none()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(Stroke::new(1.0_f32, border))
                    .rounding(3.0)
                    .inner_margin(Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Carpeta de ejemplo")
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
                ui.label(RichText::new("Tamaño de la fuente").strong().size(12.5));
                ui.label(RichText::new("Se aplica al texto de las filas del árbol.").size(11.5));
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
                "La fuente y el tamaño afectan a los dos paneles del comparador de carpetas y se guardan automáticamente.",
            )
            .weak()
            .size(10.5),
        );
    }

    fn compare_files_preferences(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let dark = ui.visuals().dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ui.visuals().widgets.noninteractive.bg_stroke.color;

        ui.heading("Comparar archivos");
        ui.label(
            RichText::new("Apariencia del texto en la vista de comparación de archivos.")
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
                ui.label(RichText::new("Elegir fuente de los archivos").strong().size(12.5));
                ui.label(
                    RichText::new(
                        "Elige una fuente monoespaciada instalada en este equipo. La vista previa usa el tamaño actual.",
                    )
                    .size(11.5),
                );
                ui.add_space(6.0);

                let selected_text = self
                    .file_font_name
                    .clone()
                    .unwrap_or_else(|| "Predeterminada".to_string());
                let mut choice_path = self.file_font_path.clone();
                let mut choice_index = self.file_font_index;
                let mut changed = false;

                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("file-font-family")
                        .selected_text(selected_text)
                        .width(310.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(&mut choice_path, None, "Predeterminada")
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
                        ui.label(RichText::new("Buscando fuentes…").weak().size(10.0));
                    } else if ui
                        .small_button("Volver a detectar")
                        .on_hover_text("Vuelve a leer las fuentes instaladas en el sistema")
                        .clicked()
                    {
                        self.restart_font_scan(ctx);
                    }
                });

                if self.font_scanning {
                    ui.label(
                        RichText::new(
                            "Leyendo las fuentes del sistema. Puedes seguir usando la predeterminada.",
                        )
                        .weak()
                        .size(10.0),
                    );
                } else if self.font_choices.as_ref().is_some_and(Vec::is_empty) {
                    ui.label(
                        RichText::new(
                            "No se detectaron fuentes instaladas; se usará la fuente predeterminada.",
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
                            "No se detectaron fuentes monoespaciadas; se usará la fuente predeterminada.",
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
                ui.label(RichText::new("Vista previa").strong().size(10.5));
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
                ui.label(RichText::new("Tamaño de la fuente").strong().size(12.5));
                ui.label(
                    RichText::new("Se aplica al texto de la comparación de archivos.").size(11.5),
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
                "La fuente y el tamaño afectan al texto de la vista de comparación de archivos y se guardan automáticamente.",
            )
            .weak()
            .size(10.5),
        );
    }

    fn apply_tree_font(
        &mut self,
        ctx: &egui::Context,
        path: Option<String>,
        index: u32,
        name: Option<String>,
    ) {
        let file_source = self
            .file_font_path
            .as_deref()
            .map(|path| (path, self.file_font_index));
        let tree_source = path.as_deref().map(|path| (path, index));
        let (tree_loaded, file_loaded) = crate::install_fonts_with(ctx, tree_source, file_source);
        if !file_loaded {
            self.file_font_path = None;
            self.file_font_index = 0;
            self.file_font_name = None;
        }

        match path {
            Some(path) if tree_loaded => {
                self.tree_font_path = Some(path);
                self.tree_font_index = index;
                self.tree_font_name = name;
                self.preferences_error = None;
            }
            Some(_) => {
                self.tree_font_path = None;
                self.tree_font_index = 0;
                self.tree_font_name = None;
                self.preferences_error = Some("No se pudo cargar la fuente seleccionada.".into());
            }
            None => {
                self.tree_font_path = None;
                self.tree_font_index = 0;
                self.tree_font_name = None;
                self.preferences_error = None;
            }
        }
        // Las definiciones nuevas se aplican al comenzar el próximo fotograma.
        self.tree_font_loaded = false;
        self.file_font_loaded = false;
        self.fonts_pending = true;
        ctx.request_repaint();
        self.save_preferences();
    }

    fn apply_file_font(
        &mut self,
        ctx: &egui::Context,
        path: Option<String>,
        index: u32,
        name: Option<String>,
    ) {
        let tree_source = self
            .tree_font_path
            .as_deref()
            .map(|path| (path, self.tree_font_index));
        let file_source = path.as_deref().map(|path| (path, index));
        let (tree_loaded, file_loaded) = crate::install_fonts_with(ctx, tree_source, file_source);
        if !tree_loaded {
            self.tree_font_path = None;
            self.tree_font_index = 0;
            self.tree_font_name = None;
        }

        match path {
            Some(path) if file_loaded => {
                self.file_font_path = Some(path);
                self.file_font_index = index;
                self.file_font_name = name;
                self.preferences_error = None;
            }
            Some(_) => {
                self.file_font_path = None;
                self.file_font_index = 0;
                self.file_font_name = None;
                self.preferences_error = Some("No se pudo cargar la fuente seleccionada.".into());
            }
            None => {
                self.file_font_path = None;
                self.file_font_index = 0;
                self.file_font_name = None;
                self.preferences_error = None;
            }
        }
        // Las definiciones nuevas se aplican al comenzar el próximo fotograma.
        self.tree_font_loaded = false;
        self.file_font_loaded = false;
        self.fonts_pending = true;
        self.invalidate_file_layouts();
        ctx.request_repaint();
        self.save_preferences();
    }

    fn invalidate_file_layouts(&mut self) {
        for tab in &mut self.tabs {
            if let Some(diff) = tab.diff.as_mut() {
                diff.invalidate_layout();
            }
        }
    }

    fn save_preferences(&mut self) {
        #[cfg(not(test))]
        {
            let preferences = Preferences {
                dark: self.dark,
                tree_font_path: self.tree_font_path.clone(),
                tree_font_name: self.tree_font_name.clone(),
                tree_font_index: self.tree_font_index,
                tree_font_size: self.tree_font_size,
                file_font_path: self.file_font_path.clone(),
                file_font_name: self.file_font_name.clone(),
                file_font_index: self.file_font_index,
                file_font_size: self.file_font_size,
            };
            self.preferences_error = preferences
                .save()
                .err()
                .map(|error| format!("No se pudieron guardar las preferencias: {error}"));
        }
    }

    fn poll_font_scan(&mut self) {
        let Some(receiver) = self.font_scan_rx.take() else {
            return;
        };
        match receiver.try_recv() {
            Ok(fonts) => {
                self.font_choices = Some(fonts);
                self.font_scanning = false;
            }
            Err(TryRecvError::Empty) => {
                self.font_scan_rx = Some(receiver);
            }
            Err(TryRecvError::Disconnected) => {
                self.font_scanning = false;
                self.font_choices = Some(Vec::new());
            }
        }
    }

    fn ensure_font_scan(&mut self, ctx: &egui::Context) {
        if self.font_choices.is_some() || self.font_scan_rx.is_some() {
            return;
        }
        self.start_font_scan(ctx);
    }

    fn restart_font_scan(&mut self, ctx: &egui::Context) {
        self.font_scan_rx = None;
        self.font_choices = None;
        self.font_scanning = false;
        self.start_font_scan(ctx);
    }

    fn start_font_scan(&mut self, ctx: &egui::Context) {
        self.font_scanning = true;
        if cfg!(test) {
            self.font_choices = Some(Vec::new());
            self.font_scanning = false;
            return;
        }
        let (tx, rx) = channel();
        self.font_scan_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let fonts = detect_system_fonts();
            let _ = tx.send(fonts);
            ctx.request_repaint();
        });
    }
}

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(windows) = std::env::var_os("WINDIR")
            .or_else(|| std::env::var_os("SystemRoot"))
            .filter(|value| !value.is_empty())
        {
            dirs.push(PathBuf::from(windows).join("Fonts"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(home).join("Library").join("Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(&home).join(".fonts"));
            dirs.push(
                PathBuf::from(&home)
                    .join(".local")
                    .join("share")
                    .join("fonts"),
            );
        }
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
    }
    dirs
}

fn face_is_monospace(face: &ttf_parser::Face<'_>) -> bool {
    let Some(reference) = face.glyph_index('M') else {
        return false;
    };
    let Some(width) = face.glyph_hor_advance(reference) else {
        return false;
    };
    ['i', 'W', '0', ' ', 'm', '.'].iter().all(|character| {
        face.glyph_index(*character)
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            == Some(width)
    })
}

pub(crate) fn detect_system_fonts() -> Vec<SystemFont> {
    let mut fonts = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut dirs = font_dirs();
    dirs.retain(|dir| dir.is_dir());

    for dir in dirs {
        for entry in WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            if fonts.len() >= 500 {
                break;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .map(|value| value.to_ascii_lowercase());
            if !matches!(extension.as_deref(), Some("ttf" | "otf" | "ttc" | "otc")) {
                continue;
            }
            let Ok(metadata) = fs::metadata(path) else {
                continue;
            };
            if metadata.len() > 64 * 1024 * 1024 {
                continue;
            }
            let Ok(data) = fs::read(path) else {
                continue;
            };
            let faces = if matches!(extension.as_deref(), Some("ttc" | "otc")) {
                ttf_parser::fonts_in_collection(&data).unwrap_or(1).min(64)
            } else {
                1
            };
            for index in 0..faces {
                let Ok(face) = ttf_parser::Face::parse(&data, index) else {
                    continue;
                };
                let family = face
                    .names()
                    .into_iter()
                    .find(|name| name.name_id == ttf_parser::name_id::FAMILY)
                    .and_then(|name| name.to_string());
                let subfamily = face
                    .names()
                    .into_iter()
                    .find(|name| name.name_id == ttf_parser::name_id::SUBFAMILY)
                    .and_then(|name| name.to_string());
                let Some(family) = family.or_else(|| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_string)
                }) else {
                    continue;
                };
                let name = match subfamily.as_deref() {
                    Some(subfamily)
                        if !subfamily.is_empty()
                            && !matches!(
                                subfamily.to_ascii_lowercase().as_str(),
                                "regular" | "book" | "normal"
                            ) =>
                    {
                        format!("{family} ({subfamily})")
                    }
                    _ => family,
                };
                let key = format!("{}|{}|{}", name.to_lowercase(), path.display(), index);
                if seen.insert(key) {
                    fonts.push(SystemFont {
                        name,
                        path: path.to_path_buf(),
                        index,
                        monospace: face_is_monospace(&face),
                    });
                }
            }
        }
    }

    fonts.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_preferencias_por_defecto_son_oscuras_y_usan_la_fuente_del_sistema() {
        let preferences = Preferences::default();
        assert!(preferences.dark);
        assert!(preferences.tree_font_path.is_none());
        assert_eq!(preferences.tree_font_size, 13.0);
        assert!(preferences.file_font_path.is_none());
        assert_eq!(preferences.file_font_size, 13.0);
    }

    #[test]
    fn las_preferencias_se_serializan_y_restauran() {
        let preferences = Preferences {
            dark: false,
            tree_font_path: Some("/ruta/fuente.ttf".into()),
            tree_font_name: Some("Fuente de prueba".into()),
            tree_font_index: 2,
            tree_font_size: 16.5,
            file_font_path: Some("/ruta/codigo.otf".into()),
            file_font_name: Some("Fuente de código".into()),
            file_font_index: 1,
            file_font_size: 15.0,
        };
        let json = serde_json::to_string(&preferences).expect("serializar preferencias");
        let restored: Preferences = serde_json::from_str(&json).expect("restaurar preferencias");
        assert!(!restored.dark);
        assert_eq!(restored.tree_font_path.as_deref(), Some("/ruta/fuente.ttf"));
        assert_eq!(restored.tree_font_name.as_deref(), Some("Fuente de prueba"));
        assert_eq!(restored.tree_font_index, 2);
        assert_eq!(restored.tree_font_size, 16.5);
        assert_eq!(restored.file_font_path.as_deref(), Some("/ruta/codigo.otf"));
        assert_eq!(restored.file_font_name.as_deref(), Some("Fuente de código"));
        assert_eq!(restored.file_font_index, 1);
        assert_eq!(restored.file_font_size, 15.0);
    }

    #[test]
    fn la_ventana_de_preferencias_se_dibuja() {
        let mut app = App::new();
        app.show_preferences = true;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| app.preferences_window(ctx));
        assert!(app.show_preferences);
    }

    #[test]
    fn la_seccion_comparar_carpetas_se_dibuja() {
        let mut app = App::new();
        app.show_preferences = true;
        app.preferences_section = 1;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| app.preferences_window(ctx));
        assert!(app.show_preferences);
    }

    #[test]
    fn cambiar_la_fuente_dentro_de_un_fotograma_no_cierra_la_aplicacion() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/ui-bold.ttf").to_string();
        let mut app = App::new();
        app.show_preferences = true;
        app.preferences_section = 1;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);

        // El cambio se hace dentro del fotograma, como en la interfaz real. La
        // vista previa no debe usar todavía la familia nueva.
        let _ = ctx.run(Default::default(), |ctx| {
            app.apply_tree_font(ctx, Some(path.clone()), 0, Some("Prueba".into()));
            app.preferences_window(ctx);
        });
        assert!(app.fonts_pending);
        assert!(!app.tree_font_loaded);

        // En el siguiente fotograma egui ya aplicó las definiciones nuevas.
        let _ = ctx.run(Default::default(), |ctx| {
            app.activate_pending_fonts();
            app.preferences_window(ctx);
        });
        assert!(app.tree_font_loaded);
    }

    #[test]
    fn la_seccion_comparar_archivos_se_dibuja() {
        let mut app = App::new();
        app.show_preferences = true;
        app.preferences_section = 2;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| app.preferences_window(ctx));
        assert!(app.show_preferences);
    }
}
