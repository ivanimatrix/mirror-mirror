//! Sistema de diseño centralizado: tokens de tema, densidad y paletas semánticas.

pub mod theme;

pub use theme::{DensityMetrics, DensityMode, ThemeMode, ThemePalette};

use eframe::egui::{
    self, Align, Align2, Layout, Margin, RichText, Rounding, Stroke, Ui,
};

/// Cabecera unificada de modal (34 px): icono, título y botón cerrar `×`.
fn ide_modal_header(ui: &mut Ui, palette: &ThemePalette, title: &str, close: &mut bool) {
    egui::Frame::none()
        .fill(palette.bg_modal)
        .inner_margin(Margin::symmetric(12.0, 6.0))
        .show(ui, |ui| {
            ui.set_min_height(22.0);
            ui.horizontal(|ui| {
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                crate::icons::paint_icon(
                    ui.painter(),
                    icon_rect,
                    crate::icons::Icon::Info,
                    palette.accent,
                );
                ui.label(
                    RichText::new(title)
                        .strong()
                        .size(13.5)
                        .color(palette.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new("×")
                                    .size(14.0)
                                    .color(palette.text_muted),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Cerrar");
                    if resp.clicked() {
                        *close = true;
                    }
                });
            });
        });
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y,
        Stroke::new(1.0_f32, palette.border_subtle),
    );
}

/// Envoltorio común de todas las ventanas modales de la aplicación.
///
/// Garantiza fondo `bg_modal`, borde `border_strong`, esquinas de 6 px y una
/// cabecera unificada con botón de cierre.
pub fn show_ide_modal(
    ctx: &egui::Context,
    palette: &ThemePalette,
    id: &str,
    title: &str,
    default_size: egui::Vec2,
    open: &mut bool,
    add_contents: impl FnOnce(&mut Ui),
) {
    let mut close = false;
    let mut window_open = *open;
    egui::Window::new(title)
        .id(egui::Id::new(id))
        .open(&mut window_open)
        .collapsible(false)
        .resizable(false)
        .fixed_size(default_size)
        .fade_in(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(palette.bg_modal)
                .stroke(Stroke::new(1.0_f32, palette.border_strong))
                .rounding(Rounding::same(6.0)),
        )
        .show(ctx, |ui| {
            // Sin animación de apertura/redimensionado: las modales mantienen
            // su tamaño fijo desde el primer frame.
            ui.style_mut().animation_time = 0.0;
            ide_modal_header(ui, palette, title, &mut close);
            add_contents(ui);
        });
    if close {
        window_open = false;
    }
    *open = window_open;
}

/// Pie de modal (42 px): fondo `bg_chrome`, borde superior sutil y contenido
/// alineado por el llamador (secundarios a la izquierda, primario a la derecha).
pub fn ide_modal_footer(ui: &mut Ui, palette: &ThemePalette, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::none()
        .fill(palette.bg_chrome)
        .inner_margin(Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_min_height(26.0);
            add_contents(ui);
        });
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y,
        Stroke::new(1.0_f32, palette.border_subtle),
    );
}

/// Paleta correspondiente al tema visual activo del contexto.
pub fn palette_for(ctx: &egui::Context) -> ThemePalette {
    ThemePalette::from_mode(if ctx.style().visuals.dark_mode {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    })
}
