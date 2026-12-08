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
mod helpers;
mod impl_files;
mod impl_fonts;
mod impl_window;
#[cfg(test)]
mod tests;
pub(crate) use helpers::*;
