//! Tokens semánticos del sistema de diseño: temas duales (`Dark`/`Light`) y
//! densidades (`Compact`/`Balanced`/`Comfortable`) construidos solo con
//! primitivas nativas de `egui`.
//!
//! Nota: la API de esquinas y sombras corresponde a `egui` 0.29 (`Rounding`,
//! `Shadow` con `offset: Vec2`); el equivalente 0.31 usa `CornerRadius`.

use eframe::egui::{
    self, vec2, Color32, FontId, Rounding, Shadow, Stroke, TextStyle, Vec2, Visuals,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DensityMode {
    Compact,
    Balanced,
    Comfortable,
}

#[derive(Clone, Copy, Debug)]
pub struct DensityMetrics {
    pub font_body: f32,
    pub font_code: f32,
    pub font_small: f32,
    pub row_height: f32,
    pub code_line_height: f32,
    pub tab_bar_height: f32,
    pub toolbar_height: f32,
    pub status_bar_height: f32,
    pub item_spacing: Vec2,
    pub button_padding: Vec2,
    pub indent: f32,
}

impl DensityMetrics {
    pub fn from_mode(mode: DensityMode) -> Self {
        match mode {
            DensityMode::Compact => Self {
                font_body: 12.0,
                font_code: 12.0,
                font_small: 10.5,
                row_height: 20.0,
                code_line_height: 17.0,
                tab_bar_height: 28.0,
                toolbar_height: 32.0,
                status_bar_height: 22.0,
                item_spacing: Vec2::new(6.0, 2.0),
                button_padding: Vec2::new(8.0, 2.5),
                indent: 14.0,
            },
            DensityMode::Balanced => Self {
                font_body: 13.0,
                font_code: 13.0,
                font_small: 11.5,
                row_height: 24.0,
                code_line_height: 19.0,
                tab_bar_height: 32.0,
                toolbar_height: 36.0,
                status_bar_height: 24.0,
                item_spacing: Vec2::new(8.0, 4.0),
                button_padding: Vec2::new(10.0, 4.0),
                indent: 16.0,
            },
            DensityMode::Comfortable => Self {
                font_body: 14.0,
                font_code: 14.0,
                font_small: 12.0,
                row_height: 28.0,
                code_line_height: 21.0,
                tab_bar_height: 36.0,
                toolbar_height: 40.0,
                status_bar_height: 26.0,
                item_spacing: Vec2::new(10.0, 6.0),
                button_padding: Vec2::new(12.0, 6.0),
                indent: 18.0,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    // Superficies
    pub bg_base: Color32,
    pub bg_chrome: Color32,
    pub bg_elevated: Color32,
    pub bg_modal: Color32,
    // Bordes
    pub border_subtle: Color32,
    pub border_strong: Color32,
    // Tipografía
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    // Acentos
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    // Semántica Diff
    pub diff_add_bg: Color32,
    pub diff_add_word: Color32,
    pub diff_add_fg: Color32,
    pub diff_del_bg: Color32,
    pub diff_del_word: Color32,
    pub diff_del_fg: Color32,
    pub diff_mod_bg: Color32,
    pub diff_mod_word: Color32,
    pub diff_mod_fg: Color32,
    pub diff_moved_bg: Color32,
    pub diff_moved_stroke: Color32,
    pub whitespace_glyph: Color32,
    pub diff_empty_hatch: Color32,
}

impl ThemePalette {
    pub fn from_mode(mode: ThemeMode) -> Self {
        let mut palette = match mode {
            ThemeMode::Dark => Self {
                bg_base: Color32::from_rgb(22, 22, 30),           // #16161E
                bg_chrome: Color32::from_rgb(31, 31, 40),         // #1F1F28
                bg_elevated: Color32::from_rgb(41, 42, 55),       // #292A37
                bg_modal: Color32::from_rgb(26, 27, 38),          // #1A1B26
                border_subtle: Color32::from_rgb(46, 48, 62),     // #2E303E
                border_strong: Color32::from_rgb(65, 72, 104),    // #414868
                text_primary: Color32::from_rgb(226, 228, 237),   // #E2E4ED
                text_secondary: Color32::from_rgb(169, 177, 214), // #A9B1D6
                text_muted: Color32::from_rgb(126, 130, 153),     // #7E8299
                accent: Color32::from_rgb(122, 162, 247),         // #7AA2F7
                accent_hover: Color32::from_rgb(137, 180, 250),   // #89B4FA
                accent_text: Color32::from_rgb(22, 22, 30),
                // Tintes suaves para no competir con el resaltado de sintaxis:
                // el fondo marca la fila y la palabra modificada destaca sin
                // saturar el bloque completo. En modo oscuro, las filas
                // modificadas usan azul frío: el ámbar translúcido se veía
                // marrón apagado sobre este fondo.
                diff_add_bg: Color32::from_rgba_unmultiplied(46, 160, 67, 34),
                diff_add_word: Color32::from_rgba_unmultiplied(46, 160, 67, 68),
                diff_add_fg: Color32::from_rgb(63, 185, 80),
                diff_del_bg: Color32::from_rgba_unmultiplied(248, 81, 73, 34),
                diff_del_word: Color32::from_rgba_unmultiplied(248, 81, 73, 68),
                diff_del_fg: Color32::from_rgb(248, 81, 73),
                diff_mod_bg: Color32::from_rgba_unmultiplied(88, 166, 255, 30),
                diff_mod_word: Color32::from_rgba_unmultiplied(88, 166, 255, 68),
                diff_mod_fg: Color32::from_rgb(121, 192, 255),
                diff_moved_bg: Color32::from_rgba_unmultiplied(163, 113, 247, 26),
                diff_moved_stroke: Color32::from_rgb(163, 113, 247),
                whitespace_glyph: Color32::TRANSPARENT,
                diff_empty_hatch: Color32::from_rgba_unmultiplied(126, 130, 153, 16),
            },
            ThemeMode::Light => Self {
                bg_base: Color32::WHITE,                       // #FFFFFF
                bg_chrome: Color32::from_rgb(244, 245, 247),   // #F4F5F7
                bg_elevated: Color32::from_rgb(232, 234, 237), // #E8EAED
                bg_modal: Color32::WHITE,
                border_subtle: Color32::from_rgb(208, 215, 222), // #D0D7DE
                border_strong: Color32::from_rgb(175, 184, 193), // #AFB8C1
                text_primary: Color32::from_rgb(31, 35, 40),     // #1F2328
                text_secondary: Color32::from_rgb(66, 74, 83),   // #424A53
                text_muted: Color32::from_rgb(101, 109, 118),    // #656D76
                accent: Color32::from_rgb(9, 105, 218),          // #0969DA
                accent_hover: Color32::from_rgb(5, 80, 174),     // #0550AE
                accent_text: Color32::WHITE,
                diff_add_bg: Color32::from_rgba_unmultiplied(46, 160, 67, 56),
                diff_add_word: Color32::from_rgba_unmultiplied(46, 160, 67, 125),
                diff_add_fg: Color32::from_rgb(26, 127, 55),
                diff_del_bg: Color32::from_rgba_unmultiplied(248, 81, 73, 56),
                diff_del_word: Color32::from_rgba_unmultiplied(248, 81, 73, 125),
                diff_del_fg: Color32::from_rgb(207, 34, 46),
                diff_mod_bg: Color32::from_rgba_unmultiplied(210, 153, 34, 52),
                diff_mod_word: Color32::from_rgba_unmultiplied(210, 153, 34, 118),
                diff_mod_fg: Color32::from_rgb(154, 103, 0),
                diff_moved_bg: Color32::from_rgba_unmultiplied(130, 80, 223, 40),
                diff_moved_stroke: Color32::from_rgb(130, 80, 223),
                whitespace_glyph: Color32::TRANSPARENT,
                diff_empty_hatch: Color32::from_rgba_unmultiplied(101, 109, 118, 22),
            },
        };
        palette.whitespace_glyph = palette.text_muted.linear_multiply(0.55);
        palette
    }

    pub fn apply(&self, ctx: &egui::Context, mode: ThemeMode, density: DensityMetrics) {
        let mut style = (*ctx.style()).clone();

        style.spacing.item_spacing = density.item_spacing;
        style.spacing.button_padding = density.button_padding;
        style.spacing.indent = density.indent;
        style.spacing.scroll.floating = false;
        style.spacing.scroll.bar_width = 10.0;

        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(density.font_body));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(density.font_body));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(density.font_code));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(density.font_small));

        let mut visuals = match mode {
            ThemeMode::Dark => Visuals::dark(),
            ThemeMode::Light => Visuals::light(),
        };

        visuals.panel_fill = self.bg_base;
        visuals.window_fill = self.bg_modal;
        visuals.extreme_bg_color = self.bg_base;
        visuals.faint_bg_color = self.bg_chrome;
        visuals.selection.bg_fill = self.accent.linear_multiply(0.30);
        visuals.selection.stroke = Stroke::new(1.0_f32, self.accent);
        visuals.window_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.window_rounding = Rounding::same(6.0);
        visuals.window_shadow = Shadow {
            offset: vec2(0.0, 8.0),
            blur: 24.0,
            spread: 0.0,
            color: Color32::from_black_alpha(if mode == ThemeMode::Dark { 140 } else { 45 }),
        };

        let r4 = Rounding::same(4.0);
        visuals.widgets.noninteractive.bg_fill = self.bg_chrome;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.noninteractive.rounding = r4;

        visuals.widgets.inactive.bg_fill = self.bg_chrome;
        visuals.widgets.inactive.weak_bg_fill = self.bg_chrome;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.inactive.rounding = r4;

        visuals.widgets.hovered.bg_fill = self.bg_elevated;
        visuals.widgets.hovered.weak_bg_fill = self.bg_elevated;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.hovered.rounding = r4;

        visuals.widgets.active.bg_fill = self.accent.linear_multiply(0.25);
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.active.rounding = r4;

        style.visuals = visuals;
        ctx.set_style(style);
    }
}
