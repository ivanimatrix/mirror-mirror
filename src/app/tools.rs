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
        egui::Window::new(crate::i18n::tr("Comparar binarios (hexadecimal)"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size([980.0, 640.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fade_in(false)
            .show(ctx, |ui| {
                ui.style_mut().animation_time = 0.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::tr("Izquierda"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.hex.left)
                            .desired_width(360.0)
                            .hint_text(crate::i18n::tr("ruta del archivo")),
                    );
                    if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.tools.hex.left = path.display().to_string();
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::tr("Derecha  "));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.hex.right)
                            .desired_width(360.0)
                            .hint_text(crate::i18n::tr("ruta del archivo")),
                    );
                    if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                            self.tools.hex.right = path.display().to_string();
                        }
                    }
                    if ui.button(crate::i18n::tr("Comparar")).clicked() {
                        self.tools.hex.error = None;
                        self.tools.hex.diff = None;
                        self.tools.hex.scroll_row = None;
                        let (left, right) = (
                            PathBuf::from(self.tools.hex.left.trim()),
                            PathBuf::from(self.tools.hex.right.trim()),
                        );
                        if left.as_os_str().is_empty() || right.as_os_str().is_empty() {
                            self.tools.hex.error = Some(crate::i18n::tr("Elige los dos archivos.").to_string());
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
                    ui.label(RichText::new(crate::i18n::tr("Selecciona dos archivos y pulsa «Comparar».")).weak());
                    return;
                };
                ui.label(
                    RichText::new(crate::trf!("Izquierda: {} bytes · Derecha: {} bytes · {} fila(s) de 16 bytes", _0 = diff.left.size, _1 = diff.right.size, _2 = diff.row_count()))
                    .weak()
                    .size(10.5),
                );
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("▲ Diferencia anterior")).clicked() {
                        match diff
                            .previous_diff(self.tools.hex.scroll_row.unwrap_or(diff.row_count()))
                        {
                            Ok(Some(row)) => self.tools.hex.scroll_row = Some(row),
                            Ok(None) => self.tools.hex.scroll_row = Some(0),
                            Err(error) => self.tools.hex.error = Some(error),
                        }
                    }
                    if ui.button(crate::i18n::tr("▼ Diferencia siguiente")).clicked() {
                        let from = self.tools.hex.scroll_row.map_or(0, |row| row + 1);
                        match diff.next_diff(from) {
                            Ok(Some(row)) => self.tools.hex.scroll_row = Some(row),
                            Ok(None) => {}
                            Err(error) => self.tools.hex.error = Some(error),
                        }
                    }
                    if ui.button(crate::i18n::tr("Contar diferencias")).clicked() {
                        match diff.diff_rows() {
                            Ok(count) => {
                                self.msg = crate::trf!("{count} fila(s) diferentes.", count = count);
                            }
                            Err(error) => self.tools.hex.error = Some(error),
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(crate::i18n::tr("Offset    Izquierda (hex / ascii)"))
                            .monospace()
                            .strong(),
                    );
                    ui.separator();
                    ui.label(RichText::new(crate::i18n::tr("Derecha (hex / ascii)")).monospace().strong());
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
                let palette = crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
                    crate::ui::ThemeMode::Dark
                } else {
                    crate::ui::ThemeMode::Light
                });
                let font = egui::FontId::monospace(11.0);
                scroll.show_rows(ui, 18.0, row_count, |ui, range| {
                    for index in range {
                        let row = match diff.row(index) {
                            Ok(row) => row,
                            Err(error) => {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                                break;
                            }
                        };
                        // Offsets en text_muted; bytes distintos resaltados con
                        // diff_mod_bg / diff_mod_fg (hex y ASCII).
                        let mut job = egui::text::LayoutJob::default();
                        let fmt = |color: Color32, background: Color32| egui::TextFormat {
                            font_id: font.clone(),
                            color,
                            background,
                            ..Default::default()
                        };
                        job.append(
                            &format!("{:08x}  ", row.offset),
                            0.0,
                            fmt(palette.text_muted, Color32::TRANSPARENT),
                        );
                        for (hex, ascii) in [
                            (&row.left_hex, &row.left_ascii),
                            (&row.right_hex, &row.right_ascii),
                        ] {
                            for (k, tok) in hex.split_whitespace().enumerate() {
                                let differs = row.diff_bytes.get(k).copied().unwrap_or(false);
                                job.append(
                                    &format!("{tok} "),
                                    0.0,
                                    fmt(
                                        if differs {
                                            palette.diff_mod_fg
                                        } else {
                                            palette.text_primary
                                        },
                                        if differs {
                                            palette.diff_mod_bg
                                        } else {
                                            Color32::TRANSPARENT
                                        },
                                    ),
                                );
                            }
                            let pad = 47usize.saturating_sub(hex.len() + 1);
                            job.append(
                                &" ".repeat(pad),
                                0.0,
                                fmt(palette.text_primary, Color32::TRANSPARENT),
                            );
                            for (k, ch) in ascii.chars().enumerate() {
                                let differs = row.diff_bytes.get(k).copied().unwrap_or(false);
                                job.append(
                                    &ch.to_string(),
                                    0.0,
                                    fmt(
                                        if differs {
                                            palette.diff_mod_fg
                                        } else {
                                            palette.text_secondary
                                        },
                                        if differs {
                                            palette.diff_mod_bg
                                        } else {
                                            Color32::TRANSPARENT
                                        },
                                    ),
                                );
                            }
                            let pad = 16usize.saturating_sub(ascii.chars().count());
                            job.append(
                                &" ".repeat(pad),
                                0.0,
                                fmt(palette.text_primary, Color32::TRANSPARENT),
                            );
                            job.append(" | ", 0.0, fmt(palette.text_muted, Color32::TRANSPARENT));
                        }
                        let galley = ui.fonts(|f| f.layout_job(job));
                        let (rect, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 18.0),
                            egui::Sense::click(),
                        );
                        ui.painter().galley(rect.min, galley, palette.text_primary);
                        if resp.clicked() {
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
        egui::Window::new(crate::i18n::tr("Comparar imágenes"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size([980.0, 680.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fade_in(false)
            .show(ctx, |ui| {
                ui.style_mut().animation_time = 0.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::tr("Izquierda"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.image.left)
                            .desired_width(340.0)
                            .hint_text(crate::i18n::tr("imagen")),
                    );
                    if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter(crate::i18n::tr("Imagen"), &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tiff"])
                            .pick_file()
                        {
                            self.tools.image.left = path.display().to_string();
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::tr("Derecha  "));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tools.image.right)
                            .desired_width(340.0)
                            .hint_text(crate::i18n::tr("imagen")),
                    );
                    if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter(crate::i18n::tr("Imagen"), &["png", "jpg", "jpeg", "gif", "bmp", "webp", "tiff"])
                            .pick_file()
                        {
                            self.tools.image.right = path.display().to_string();
                        }
                    }
                    if ui.button(crate::i18n::tr("Comparar")).clicked() {
                        self.tools.image.error = None;
                        self.tools.image.diff = None;
                        self.tools.image.textures = None;
                        let (left, right) = (
                            PathBuf::from(self.tools.image.left.trim()),
                            PathBuf::from(self.tools.image.right.trim()),
                        );
                        if left.as_os_str().is_empty() || right.as_os_str().is_empty() {
                            self.tools.image.error = Some(crate::i18n::tr("Elige las dos imágenes.").to_string());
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
                    ui.label(RichText::new(crate::i18n::tr("Selecciona dos imágenes y pulsa «Comparar».")).weak());
                    return;
                };
                ui.horizontal_wrapped(|ui| {
                    let mode = if self.tools.image.show_diff {
                        2
                    } else if self.tools.image.overlay {
                        1
                    } else {
                        0
                    };
                    let mut new_mode = mode;
                    ui.selectable_value(&mut new_mode, 0, crate::i18n::tr("Side-by-Side"));
                    ui.selectable_value(&mut new_mode, 1, crate::i18n::tr("Onion Skin"));
                    ui.selectable_value(&mut new_mode, 2, crate::i18n::tr("Pixel Diff"));
                    if new_mode != mode {
                        self.tools.image.overlay = new_mode == 1;
                        self.tools.image.show_diff = new_mode == 2;
                    }
                    if new_mode == 1 {
                        ui.label(crate::i18n::tr("Opacidad"));
                        ui.add(egui::Slider::new(&mut self.tools.image.opacity, 0.0..=1.0));
                    }
                    ui.label(crate::i18n::tr("Zoom"));
                    ui.add(egui::Slider::new(&mut self.tools.image.zoom, 0.1..=8.0).logarithmic(true));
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
                let palette = crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
                    crate::ui::ThemeMode::Dark
                } else {
                    crate::ui::ThemeMode::Light
                });
                // Tablero de ajedrez sutil para las transparencias.
                let checker = |p: &egui::Painter, rect: egui::Rect| {
                    p.rect_filled(rect, 0.0, palette.bg_chrome);
                    let sq = 8.0;
                    let mut y = rect.top();
                    let mut ri = 0;
                    while y < rect.bottom() {
                        let mut x = rect.left();
                        let mut ci = 0;
                        while x < rect.right() {
                            if (ri + ci) % 2 == 0 {
                                p.rect_filled(
                                    egui::Rect::from_min_max(
                                        egui::pos2(x, y),
                                        egui::pos2(
                                            (x + sq).min(rect.right()),
                                            (y + sq).min(rect.bottom()),
                                        ),
                                    ),
                                    0.0,
                                    palette.bg_elevated,
                                );
                            }
                            x += sq;
                            ci += 1;
                        }
                        y += sq;
                        ri += 1;
                    }
                };
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ScrollArea::both()
                    .id_salt("image-compare")
                    .auto_shrink([false, false])
                    .max_height(500.0)
                    .show(ui, |ui| {
                        if self.tools.image.show_diff {
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            checker(ui.painter(), rect);
                            ui.painter()
                                .image(textures.diff.id(), rect, uv, Color32::WHITE);
                        } else if self.tools.image.overlay {
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            checker(ui.painter(), rect);
                            ui.painter()
                                .image(textures.left.id(), rect, uv, Color32::WHITE);
                            let tint = Color32::from_white_alpha(
                                (self.tools.image.opacity.clamp(0.0, 1.0) * 255.0) as u8,
                            );
                            ui.painter().image(textures.right.id(), rect, uv, tint);
                        } else {
                            ui.horizontal_top(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(crate::i18n::tr("Izquierda")).strong().size(10.5));
                                    let (rect, _) =
                                        ui.allocate_exact_size(size, egui::Sense::hover());
                                    checker(ui.painter(), rect);
                                    ui.painter()
                                        .image(textures.left.id(), rect, uv, Color32::WHITE);
                                });
                                ui.add_space(8.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(crate::i18n::tr("Derecha")).strong().size(10.5));
                                    let (rect, _) =
                                        ui.allocate_exact_size(size, egui::Sense::hover());
                                    checker(ui.painter(), rect);
                                    ui.painter()
                                        .image(textures.right.id(), rect, uv, Color32::WHITE);
                                });
                            });
                        }
                    });
                // Panel inferior de metadatos.
                egui::Frame::none()
                    .fill(palette.bg_chrome)
                    .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(crate::trf!("Izquierda {}x{} ({}) · Derecha {}x{} ({}) · {} píxeles diferentes ({:.2} %)", _0 = diff.left_meta.width, _1 = diff.left_meta.height, _2 = diff.left_meta.color, _3 = diff.right_meta.width, _4 = diff.right_meta.height, _5 = diff.right_meta.color, _6 = diff.different_pixels, _7 = format!("{:.2}", diff.difference_ratio() * 100.0)))
                            .size(10.5)
                            .color(palette.text_secondary),
                        );
                    });
            });
        self.tools.image_open = open;
    }
}
