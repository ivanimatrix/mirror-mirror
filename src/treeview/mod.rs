//! Listado inmediato de la estructura de cada carpeta.
//!
//! En cuanto se elige una carpeta (a la izquierda o a la derecha) se muestra su contenido
//! en el panel, sin esperar a pulsar «Comparar».

use crate::remote;
use crate::scan::{Entry, Meta, Status};
use crate::{
    paint_side, side_matches, status_text, warn_color, App, DeletePrompt, DiffSide, ManageAct,
    ManagePrompt, PropertiesDialog,
};
use eframe::egui::{self, vec2, Align, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, Ui};
use ignore::gitignore::Gitignore;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::time::SystemTime;

const TREE_INDENT: f32 = 16.0;

/// Carga el matcher de .gitignore desde la raíz del repositorio.
fn load_gitignore(root: &Path) -> Option<Gitignore> {
    let gitignore_path = root.join(".gitignore");
    if gitignore_path.exists() {
        Gitignore::new(&gitignore_path).0.into()
    } else {
        None
    }
}

/// Carga el .gitignore que corresponde a un origen, si es una carpeta local.
fn gitignore_for(spec: Option<&remote::Spec>) -> Option<Gitignore> {
    match spec {
        Some(remote::Spec::Local(p)) => load_gitignore(p),
        _ => None,
    }
}

/// Filtra las filas según .gitignore si la opción está activada.
fn filter_gitignored(rows: &[TreeRow], matcher: Option<&Gitignore>, hide: bool) -> Vec<TreeRow> {
    let Some(matcher) = matcher else {
        return rows.to_vec();
    };
    if !hide {
        return rows.to_vec();
    }
    rows.iter()
        .filter(|r| {
            !matcher
                .matched_path_or_any_parents(r.rel.as_path(), r.is_dir)
                .is_ignore()
        })
        .cloned()
        .collect()
}

/// ¿Debe ocultarse esta fila de la comparación por .gitignore?
///
/// Se oculta solo si todos los lados en los que existe la fila la ignoran. Así
/// un archivo que existe a ambos lados y solo está ignorado en uno sigue visible.
pub fn hidden_by_gitignore(
    e: &Entry,
    gi_l: Option<&Gitignore>,
    hide_l: bool,
    gi_r: Option<&Gitignore>,
    hide_r: bool,
) -> bool {
    let hidden_on = |left: bool| -> Option<bool> {
        let (exists, gi, hide) = if left {
            (e.left.is_some(), gi_l, hide_l)
        } else {
            (e.right.is_some(), gi_r, hide_r)
        };
        if !exists {
            return None;
        }
        if !hide {
            return Some(false);
        }
        Some(gi.is_some_and(|m| {
            m.matched_path_or_any_parents(e.rel.as_path(), e.is_dir)
                .is_ignore()
        }))
    };
    let hl = hidden_on(true);
    let hr = hidden_on(false);
    (hl.is_some() || hr.is_some()) && hl.unwrap_or(true) && hr.unwrap_or(true)
}

/// Inserta las filas hijas justo debajo de su carpeta y actualiza el estado lazy.
fn insert_children(tree: &mut SideTree, dir: &Path, rows: Vec<TreeRow>) {
    tree.loaded.insert(dir.to_path_buf());
    let Some(pos) = tree.rows.iter().position(|r| r.rel == dir) else {
        return;
    };
    if tree.expand_all {
        for r in &rows {
            if r.is_dir {
                tree.expanded.insert(r.rel.clone());
            }
        }
    }
    tree.rows.splice(pos + 1..pos + 1, rows);
}

#[derive(Clone)]
pub struct TreeRow {
    pub rel: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub depth: usize,
}

#[derive(Default)]
pub struct SideTree {
    pub rows: Vec<TreeRow>,
    pub loading: bool,
    pub error: Option<String>,
    /// Texto que describe el origen (ruta o conexión).
    pub label: String,
    /// Carpetas desplegadas (como en un explorador de archivos). Por defecto todas contraídas.
    pub expanded: HashSet<PathBuf>,
    /// Carpetas cuyo contenido inmediato ya se cargó (incluye la raíz vacía).
    pub loaded: HashSet<PathBuf>,
    /// Carpetas cuyo contenido se está pidiendo en segundo plano.
    pub loading_dirs: HashSet<PathBuf>,
    /// «Expandir todo»: las carpetas que se carguen se desplegarán solas.
    pub expand_all: bool,
    /// Matcher para .gitignore (si el lado es un repo git local).
    pub gitignore: Option<Gitignore>,
    /// Si true, oculta archivos/carpetas que coincidan con .gitignore.
    pub hide_gitignored: bool,
    /// Elemento al que debe desplazarse el panel tras una búsqueda.
    pub scroll_to: Option<PathBuf>,
    /// Cargador en segundo plano con conexión reutilizada para este lado.
    pub(crate) loader: Option<TreeLoader>,
}

/// Conexión persistente de un lado para cargar carpetas al desplegarlas.
/// Evita un handshake SSH/auth nuevo por cada carpeta expandida en remoto.
pub(crate) struct TreeLoader {
    pub(crate) spec: remote::Spec,
    pub(crate) tx: Sender<TreeReq>,
}

/// Petición de listado de una carpeta para el cargador de un lado.
pub(crate) struct TreeReq {
    pub(crate) gen: u64,
    pub(crate) dir: PathBuf,
}

/// Información compacta que se muestra en la cabecera de cada panel del árbol.
pub(crate) struct TreePaneInfo {
    pub protocol: &'static str,
    pub path: String,
    pub branch: Option<String>,
    pub dirty: usize,
}

/// Acciones que el menú contextual del árbol puede pedir a la aplicación.
#[derive(Default)]
pub(crate) struct TreeActions {
    manage: Option<ManagePrompt>,
    /// Copiar desde este lado al contrario (`true` = de izquierda a derecha).
    copy: Option<bool>,
    /// Abrir la diferencia de esta ruta en una pestaña.
    diff: Option<PathBuf>,
    /// Mostrar propiedades de `(lado, ruta)`.
    properties: Option<(bool, PathBuf)>,
    /// Abrir la ventana de sincronización.
    sync: bool,
    /// Carpeta recién desplegada: adelantar su verificación si hay un escaneo activo.
    prioritize_folder: Option<PathBuf>,
    /// Doble clic en una carpeta antes de comparar: lanzar la comparación en
    /// segundo plano y priorizar esa carpeta.
    compare_folder: Option<PathBuf>,
}

/// Resultado de un listado en segundo plano.
pub struct TreeMsg {
    pub left: bool,
    /// Se descarta si ya hay un listado más reciente de ese lado.
    pub gen: u64,
    /// Carpeta listada; vacía para la raíz.
    pub dir: PathBuf,
    pub res: Result<(Vec<TreeRow>, Option<Gitignore>), String>,
}
mod helpers;
mod impl_panes;
mod impl_state;
pub(crate) use helpers::*;
