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
    // Fuente UI principal (usar bold como regular para soporte Unicode completo)
    defs.font_data.insert(
        "ui".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/ui-bold.ttf")),
    );
    // Noto Sans como fallback Unicode para caracteres como á, é, í, ó, ú, ñ, etc.
    // Comentado temporalmente por error en la descarga del archivo de fuente.
    /*
    defs.font_data.insert(
        "noto-sans".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/noto-sans-regular.ttf")),
    );
    */
    // Conservar los fallbacks por defecto de egui (NotoEmoji/emoji-icon-font)
    // para que los iconos Unicode del menú «Lugares» no se muestren como «?».
    let default_fallbacks = defs
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    // Familia de fuentes proporcional (usada por defecto): UI + fallbacks Unicode
    let mut proportional = Vec::with_capacity(default_fallbacks.len() + 1);
    proportional.push("ui".to_owned());
    proportional.extend(default_fallbacks.iter().cloned());
    defs.families
        .insert(egui::FontFamily::Proportional, proportional);
    // Fuente bold personalizada para metadatos y jerarquía
    defs.font_data.insert(
        "ui-bold".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/ui-bold.ttf")),
    );
    let mut bold_family = Vec::with_capacity(default_fallbacks.len() + 1);
    bold_family.push("ui-bold".to_owned());
    bold_family.extend(default_fallbacks);
    defs.families
        .insert(egui::FontFamily::Name("ui-bold".into()), bold_family);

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

/// Aplica el sistema de diseño (`ui::theme`): paleta semántica del tema y
/// métricas de densidad sobre el estilo global de egui.
pub(crate) fn apply_theme(
    ctx: &egui::Context,
    theme: crate::ui::ThemeMode,
    density: crate::ui::DensityMode,
) {
    crate::ui::ThemePalette::from_mode(theme).apply(
        ctx,
        theme,
        crate::ui::DensityMetrics::from_mode(density),
    );
    // Las ventanas se abren con tamaño fijo: sin animaciones de aparición,
    // cierre, cambio de tamaño ni transiciones internas.
    ctx.style_mut(|s| s.animation_time = 0.0);
}
