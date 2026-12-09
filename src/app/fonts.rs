#![allow(unused_imports)]
use crate::*;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Painter, Rect,
    RichText, Rounding, Sense, Stroke, Ui, Visuals,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

/// Fuente negrita real para metadatos y jerarquía (egui no trae bold).
#[cfg(test)]
pub(crate) fn install_fonts(ctx: &egui::Context) {
    let _ = install_fonts_with(ctx, None, None);
}
/// Instala las fuentes de la interfaz y las fuentes personalizadas del árbol y
/// de la comparación de archivos. Devuelve si cada una se pudo cargar.
pub(crate) fn install_fonts_with(
    ctx: &egui::Context,
    tree_font: Option<(&str, u32)>,
    file_font: Option<(&str, u32)>,
) -> (bool, bool) {
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "ui-bold".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/ui-bold.ttf")),
    );
    defs.families.insert(
        egui::FontFamily::Name("ui-bold".into()),
        vec!["ui-bold".to_owned(), "Ubuntu-Light".to_owned()],
    );

    pub(crate) fn add_custom(
        defs: &mut egui::FontDefinitions,
        source: Option<(&str, u32)>,
        slot: &str,
        family: &str,
        fallback: &str,
    ) -> bool {
        let Some((path, index)) = source else {
            return false;
        };
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        if ttf_parser::Face::parse(&bytes, index).is_err() {
            return false;
        }
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        defs.font_data.insert(slot.to_owned(), data);
        defs.families.insert(
            egui::FontFamily::Name(family.into()),
            vec![slot.to_owned(), fallback.to_owned()],
        );
        true
    }

    let tree_loaded = add_custom(
        &mut defs,
        tree_font,
        "tree-font",
        TREE_FONT_FAMILY,
        "Ubuntu-Light",
    );
    let file_loaded = add_custom(&mut defs, file_font, "file-font", FILE_FONT_FAMILY, "Hack");
    ctx.set_fonts(defs);
    (tree_loaded, file_loaded)
}

pub(crate) fn apply_style(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals(if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    });
    ctx.style_mut(|s| {
        // Las ventanas se abren con tamaño fijo: sin animaciones de aparición,
        // cierre, cambio de tamaño ni transiciones internas.
        s.animation_time = 0.0;
        s.spacing.item_spacing = vec2(8.0, 4.0);
        s.spacing.button_padding = vec2(10.0, 4.0);
        // Estilo plano de la propuesta minimalista: sin esquinas redondeadas.
        let r = Rounding::same(0.0);
        s.visuals.window_rounding = r;
        s.visuals.menu_rounding = r;
        s.visuals.widgets.noninteractive.rounding = r;
        s.visuals.widgets.inactive.rounding = r;
        s.visuals.widgets.hovered.rounding = r;
        s.visuals.widgets.active.rounding = r;
        s.visuals.widgets.open.rounding = r;
        s.visuals.selection.bg_fill = accent(dark);
        s.visuals.panel_fill = if dark {
            Color32::from_rgb(24, 26, 31)
        } else {
            Color32::from_rgb(247, 248, 250)
        };
        s.visuals.extreme_bg_color = if dark {
            Color32::from_rgb(18, 20, 24)
        } else {
            Color32::from_rgb(255, 255, 255)
        };
        // Cabeceras y superficies planas, un punto por encima del fondo.
        s.visuals.widgets.noninteractive.bg_fill = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        s.visuals.widgets.noninteractive.bg_stroke = Stroke::new(
            1.0_f32,
            if dark {
                Color32::from_rgb(45, 49, 57)
            } else {
                Color32::from_rgb(214, 218, 224)
            },
        );
        s.visuals.widgets.inactive.bg_fill = if dark {
            Color32::from_rgb(38, 42, 49)
        } else {
            Color32::from_rgb(228, 231, 236)
        };
        s.visuals.widgets.hovered.bg_fill = if dark {
            Color32::from_rgb(48, 53, 62)
        } else {
            Color32::from_rgb(218, 222, 228)
        };
        s.visuals.widgets.active.bg_fill = if dark {
            Color32::from_rgb(56, 62, 72)
        } else {
            Color32::from_rgb(206, 211, 219)
        };
    });
}
