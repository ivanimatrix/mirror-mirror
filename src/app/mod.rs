//! Arranque de la aplicación y módulos de interfaz.

mod app_impl;
mod branches;
mod copy;
mod exclusions;
mod folders;
mod fonts;
mod format;
mod helpers;
mod helpers_ui;
mod manage;
mod menu;
mod models;
mod path_edit;
mod remote_browse;
mod search;
mod search_window;
mod sessions;
mod state;
mod status;
mod sync;
mod sync_execute;
mod sync_plan;
mod sync_window;
#[cfg(test)]
mod tests;
mod tools;
mod vault_window;
mod worker;
mod workspaces;
pub(crate) use fonts::*;
pub(crate) use format::*;
pub(crate) use helpers::*;
pub(crate) use helpers_ui::*;
pub(crate) use models::*;
pub(crate) use path_edit::*;
pub(crate) use status::*;
pub(crate) use sync_execute::*;
pub(crate) use sync_plan::*;
pub(crate) use tools::*;

use crate::{preferences, App};
use eframe::egui;

/// Nombre de la familia de egui que se registra para la fuente del árbol.
pub(crate) const TREE_FONT_FAMILY: &str = "tree-font";
/// Nombre de la familia de egui que se registra para la fuente de archivos.
pub(crate) const FILE_FONT_FAMILY: &str = "file-font";

fn load_icon() -> egui::IconData {
    // Intenta cargar el icono PNG de 256x256 (buen tamaño para ventana/tray).
    let png_bytes = include_bytes!("../../assets/icon-256.png");
    let image = image::load_from_memory(png_bytes)
        .map(|img| img.into_rgba8())
        .unwrap_or_else(|_| image::RgbaImage::new(1, 1));
    let (width, height) = image.dimensions();
    egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }
}

pub(crate) fn run() -> eframe::Result<()> {
    let icon = load_icon();
    let app_title = crate::trf!("Mirror Mirror v{}", _0 = env!("CARGO_PKG_VERSION"));
    let options = eframe::NativeOptions {
        // Noto Sans se usa como fallback Unicode automáticamente para caracteres
        // como á, é, í, ó, ú, ñ, etc. El soporte IME completo requiere configuración
        // adicional del event loop de winit.
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title(&app_title)
            .with_app_id("mirror-mirror")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        &app_title,
        options,
        Box::new(|cc| {
            let mut preferences = preferences::Preferences::load();
            let (tree_loaded, file_loaded) = install_fonts_with(
                &cc.egui_ctx,
                preferences
                    .tree_font_path
                    .as_deref()
                    .map(|path| (path, preferences.tree_font_index)),
                preferences
                    .file_font_path
                    .as_deref()
                    .map(|path| (path, preferences.file_font_index)),
            );
            let mut changed = false;
            if preferences.tree_font_path.is_some() && !tree_loaded {
                preferences.tree_font_path = None;
                preferences.tree_font_name = None;
                preferences.tree_font_index = 0;
                changed = true;
            }
            if preferences.file_font_path.is_some() && !file_loaded {
                preferences.file_font_path = None;
                preferences.file_font_name = None;
                preferences.file_font_index = 0;
                changed = true;
            }
            if changed {
                let _ = preferences.save();
            }
            apply_theme(
                &cc.egui_ctx,
                preferences.theme_mode,
                preferences.density_mode,
            );
            Ok(Box::new(App::with_preferences(preferences)))
        }),
    )
}
