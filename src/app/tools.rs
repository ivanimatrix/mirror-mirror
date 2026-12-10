#![allow(unused_imports)]
use crate::*;
use eframe::egui::{self, vec2, Color32, RichText, ScrollArea, Ui};
use std::path::PathBuf;

/// Estado de las herramientas auxiliares de comparación.
#[derive(Default)]
pub(crate) struct ToolsState {
    pub(crate) hex_open: bool,
    pub(crate) image_open: bool,
    pub(crate) hex: HexTool,
    pub(crate) image: ImageTool,
}

#[derive(Default)]
pub(crate) struct HexTool {
    pub(crate) left: String,
    pub(crate) right: String,
    pub(crate) diff: Option<crate::hex_diff::HexDiff>,
    pub(crate) error: Option<String>,
    pub(crate) scroll_row: Option<usize>,
}

struct ImageTextures {
    left: egui::TextureHandle,
    right: egui::TextureHandle,
    diff: egui::TextureHandle,
}

pub(crate) struct ImageTool {
    pub(crate) left: String,
    pub(crate) right: String,
    pub(crate) diff: Option<crate::image_diff::ImageDiff>,
    textures: Option<ImageTextures>,
    pub(crate) zoom: f32,
    pub(crate) overlay: bool,
    pub(crate) opacity: f32,
    pub(crate) show_diff: bool,
    pub(crate) error: Option<String>,
}

impl Default for ImageTool {
    fn default() -> Self {
        Self {
            left: String::new(),
            right: String::new(),
            diff: None,
            textures: None,
            zoom: 1.0,
            overlay: false,
            opacity: 0.5,
            show_diff: false,
            error: None,
        }
    }
}

impl App {
    pub(crate) fn tools_windows(&mut self, ctx: &egui::Context) {
        self.hex_tool_window(ctx);
        self.image_tool_window(ctx);
    }

    fn hex_tool_window(&mut self, ctx: &egui::Context) {
        if !self.tools.hex_open {
            return;
        }
        let mut open = self.tools.hex_open;
        egui::Window::new("Comparar binarios (hexadecimal)")
            .open(&mut open)
            .fixed_size([980.0, 640.0])
            .fade_in(false)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Izquierda");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.hex.left)
                            .desired_width(360.0)
                            .hint_text("ruta del archivo"),
                    );
                    if ui.button("Examinar…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.tools.hex.left = path.display().to_string();
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Derecha  ");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.hex.right)
                            .desired_width(360.0)
                            .hint_text("ruta del archivo"),
                    );
                    if ui.button("Examinar…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.tools.hex.right = path.display().to_string();
                        }
                    }
                    if ui.button("Comparar").clicked() {
                        self.tools.hex.error = None;
                        self.tools.hex.diff = None;
                        self.tools.hex.scroll_row = None;
                        let (left, right) = (
                            PathBuf::from(self.tools.hex.left.trim()),
                            PathBuf::from(self.tools.hex.right.trim()),
                        );
                        if left.as_os_str().is_empty() || right.as_os_str().is_empty() {
                            self.tools.hex.error = Some("Elige los dos archivos.".to_string());
                        } else {
                            match crate::hex_diff::HexDiff::open(&left, &right) {
                                Ok(diff) => self.tools.hex.diff = Some(diff),
                                Err(error) => self.tools.hex.error = Some(error),
                            }
                        }
                    }
                });
                if let Some(error) = &self.tools.hex.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                let Some(diff) = self.tools.hex.diff.as_mut() else {
                    ui.label(RichText::new("Selecciona dos archivos y pulsa «Comparar».").weak());
                    return;
                };
                ui.label(
                    RichText::new(format!(
                        "Izquierda: {} bytes · Derecha: {} bytes · {} fila(s) de 16 bytes",
                        diff.left.size,
                        diff.right.size,
                        diff.row_count()
                    ))
                    .weak()
                    .size(10.5),
                );
                ui.horizontal(|ui| {
                    if ui.button("▲ Diferencia anterior").clicked() {
                        match diff
                            .previous_diff(self.tools.hex.scroll_row.unwrap_or(diff.row_count()))
                        {
                            Ok(Some(row)) => self.tools.hex.scroll_row = Some(row),
                            Ok(None) => self.tools.hex.scroll_row = Some(0),
                            Err(error) => self.tools.hex.error = Some(error),
                        }
                    }
                    if ui.button("▼ Diferencia siguiente").clicked() {
                        let from = self.tools.hex.scroll_row.map_or(0, |row| row + 1);
                        match diff.next_diff(from) {
                            Ok(Some(row)) => self.tools.hex.scroll_row = Some(row),
                            Ok(None) => {}
                            Err(error) => self.tools.hex.error = Some(error),
                        }
                    }
                    if ui.button("Contar diferencias").clicked() {
                        match diff.diff_rows() {
                            Ok(count) => {
                                self.msg = format!("{count} fila(s) diferentes.");
                            }
                            Err(error) => self.tools.hex.error = Some(error),
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Offset    Izquierda (hex / ascii)")
                            .monospace()
                            .strong(),
                    );
                    ui.separator();
                    ui.label(RichText::new("Derecha (hex / ascii)").monospace().strong());
                });
                let row_count = diff.row_count();
                let mut go_to = None;
                let mut scroll = ScrollArea::vertical()
                    .id_salt("hex-compare")
                    .auto_shrink([false, false])
                    .max_height(470.0);
                if let Some(row) = self.tools.hex.scroll_row.take() {
                    scroll = scroll.vertical_scroll_offset(row as f32 * 18.0);
                }
                scroll.show_rows(ui, 18.0, row_count, |ui, range| {
                    for index in range {
                        let row = match diff.row(index) {
                            Ok(row) => row,
                            Err(error) => {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                                break;
                            }
                        };
                        let color = if row.same {
                            ui.visuals().weak_text_color()
                        } else {
                            Color32::from_rgb(220, 90, 80)
                        };
                        let line = format!(
                            "{:08x}  {:<47} {:<16} | {:<47} {:<16}",
                            row.offset,
                            row.left_hex,
                            row.left_ascii,
                            row.right_hex,
                            row.right_ascii
                        );
                        if ui
                            .add(egui::Label::new(
                                RichText::new(line).monospace().size(11.0).color(color),
                            ))
                            .clicked()
                        {
                            go_to = Some(index);
                        }
                    }
                });
                if let Some(row) = go_to {
                    self.tools.hex.scroll_row = Some(row);
                }
            });
        self.tools.hex_open = open;
    }

    fn image_tool_window(&mut self, ctx: &egui::Context) {
        if !self.tools.image_open {
            return;
        }
        let mut open = self.tools.image_open;
        egui::Window::new("Comparar imágenes")
            .open(&mut open)
            .fixed_size([980.0, 680.0])
            .fade_in(false)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Izquierda");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.image.left)
                            .desired_width(340.0)
                            .hint_text("imagen"),
                    );
                    if ui.button("Examinar…").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Imagen", &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tiff"])
                            .pick_file()
                        {
                            self.tools.image.left = path.display().to_string();
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Derecha  ");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.image.right)
                            .desired_width(340.0)
                            .hint_text("imagen"),
                    );
                    if ui.button("Examinar…").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Imagen", &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tiff"])
                            .pick_file()
                        {
                            self.tools.image.right = path.display().to_string();
                        }
                    }
                    if ui.button("Comparar").clicked() {
                        self.tools.image.error = None;
                        self.tools.image.diff = None;
                        self.tools.image.textures = None;
                        let (left, right) = (
                            PathBuf::from(self.tools.image.left.trim()),
                            PathBuf::from(self.tools.image.right.trim()),
                        );
                        if left.as_os_str().is_empty() || right.as_os_str().is_empty() {
                            self.tools.image.error = Some("Elige las dos imágenes.".to_string());
                        } else {
                            match crate::image_diff::ImageDiff::open(&left, &right) {
                                Ok(diff) => {
                                    let preview = diff.preview(1600);
                                    let to_texture = |name: &str, bytes: &[u8]| {
                                        let image = egui::ColorImage::from_rgba_unmultiplied(
                                            [preview.width as usize, preview.height as usize],
                                            bytes,
                                        );
                                        ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
                                    };
                                    self.tools.image.textures = Some(ImageTextures {
                                        left: to_texture("image-left", &preview.left),
                                        right: to_texture("image-right", &preview.right),
                                        diff: to_texture("image-diff", &preview.diff),
                                    });
                                    self.tools.image.diff = Some(diff);
                                }
                                Err(error) => self.tools.image.error = Some(error),
                            }
                        }
                    }
                });
                if let Some(error) = &self.tools.image.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                let Some(diff) = self.tools.image.diff.as_ref() else {
                    ui.label(RichText::new("Selecciona dos imágenes y pulsa «Comparar».").weak());
                    return;
                };
                ui.label(
                    RichText::new(format!(
                        "Izquierda {}x{} ({}) · Derecha {}x{} ({}) · {} píxeles diferentes ({:.2} %)",
                        diff.left_meta.width,
                        diff.left_meta.height,
                        diff.left_meta.color,
                        diff.right_meta.width,
                        diff.right_meta.height,
                        diff.right_meta.color,
                        diff.different_pixels,
                        diff.difference_ratio() * 100.0
                    ))
                    .weak()
                    .size(10.5),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label("Zoom");
                    ui.add(egui::Slider::new(&mut self.tools.image.zoom, 0.1..=8.0).logarithmic(true));
                    ui.checkbox(&mut self.tools.image.overlay, "Superponer");
                    if self.tools.image.overlay {
                        ui.label("Opacidad");
                        ui.add(egui::Slider::new(&mut self.tools.image.opacity, 0.0..=1.0));
                    }
                    ui.checkbox(&mut self.tools.image.show_diff, "Mapa de diferencias");
                });
                let Some(textures) = self.tools.image.textures.as_ref() else {
                    return;
                };
                let zoom = self.tools.image.zoom.max(0.1);
                let preview_size = self
                    .tools
                    .image
                    .textures
                    .as_ref()
                    .map(|_| ())
                    .and(Some((1600.0_f32, diff.width, diff.height)));
                let (base_w, base_h) = preview_size
                    .map(|(max, width, height)| {
                        let scale = (max / width.max(1) as f32)
                            .min(max / height.max(1) as f32)
                            .min(1.0);
                        (width as f32 * scale, height as f32 * scale)
                    })
                    .unwrap_or((diff.width as f32, diff.height as f32));
                let size = vec2(base_w * zoom, base_h * zoom);
                ScrollArea::both()
                    .id_salt("image-compare")
                    .auto_shrink([false, false])
                    .max_height(500.0)
                    .show(ui, |ui| {
                        if self.tools.image.show_diff {
                            ui.image((textures.diff.id(), size));
                        } else if self.tools.image.overlay {
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            ui.painter().image(
                                textures.left.id(),
                                rect,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                            let tint = Color32::from_white_alpha(
                                (self.tools.image.opacity.clamp(0.0, 1.0) * 255.0) as u8,
                            );
                            ui.painter().image(
                                textures.right.id(),
                                rect,
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                tint,
                            );
                        } else {
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Izquierda").strong().size(10.5));
                                    ui.image((textures.left.id(), size));
                                });
                                ui.add_space(8.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Derecha").strong().size(10.5));
                                    ui.image((textures.right.id(), size));
                                });
                            });
                        }
                    });
            });
        self.tools.image_open = open;
    }
}
