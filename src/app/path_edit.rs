//! Path autocomplete functionality for folder and file path editing.
//!
//! This module provides path query parsing, directory listing, and suggestion
//! display functionality used by both the folder comparison bar (`path_bar_side`)
//! and the tab file header path fields (`path_field`).

use crate::*;
use eframe::egui::{
    self, vec2, Color32, RichText,
};
use std::path::Path;
use std::sync::Arc;

/// Sugerencia de autocompletado para el campo de ruta.
#[derive(Clone)]
pub(crate) struct PathSuggestion {
    pub(crate) name: String,
    pub(crate) full: String,
    pub(crate) is_dir: bool,
}

pub(crate) type PathDirRows = Vec<(String, bool)>;
pub(crate) type PathSugRx = Arc<
    std::sync::Mutex<std::sync::mpsc::Receiver<(String, Result<PathDirRows, String>)>>,
>;

/// Estado del campo de ruta de un lado: último texto visto, borrador, edición
/// activa y sugerencias del directorio que se está escribiendo.
#[derive(Clone)]
pub(crate) struct PathEdit {
    pub(crate) source: String,
    pub(crate) text: String,
    pub(crate) editing: bool,
    pub(crate) focus_pending: bool,
    /// Sugerencia resaltada con las flechas (si la hay).
    pub(crate) sel: Option<usize>,
    /// Clave del directorio cuyas entradas están en `sug_rows`.
    pub(crate) sug_dir_key: String,
    pub(crate) sug_rows: Arc<PathDirRows>,
    /// Petición en segundo plano del listado (solo orígenes no locales).
    pub(crate) sug_rx: Option<PathSugRx>,
}

impl PathEdit {
    pub(crate) fn new(source: String) -> Self {
        Self {
            source: source.clone(),
            text: source,
            editing: false,
            focus_pending: false,
            sel: None,
            sug_dir_key: String::new(),
            sug_rows: Arc::new(Vec::new()),
            sug_rx: None,
        }
    }

    pub(crate) fn clear_suggestions(&mut self) {
        self.sel = None;
        self.sug_dir_key.clear();
        self.sug_rows = Arc::new(Vec::new());
        self.sug_rx = None;
    }
}

/// Parte de la ruta que corresponde al directorio que hay que listar y el
/// prefijo del nombre que se está escribiendo en él.
pub(crate) struct PathQuery {
    pub(crate) dir: String,
    pub(crate) dir_key: String,
    pub(crate) prefix: String,
    /// Texto original hasta antes del prefijo; sirve para reconstruir la
    /// sugerencia completa conservando cómo escribió la ruta el usuario.
    pub(crate) edit_base: String,
    pub(crate) local: bool,
}

pub(crate) fn local_query_parts(text: &str) -> (String, String) {
    if text.is_empty() {
        return (".".into(), String::new());
    }
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    if text.chars().last().is_some_and(is_sep) {
        return (text.to_string(), String::new());
    }
    if let Some(i) = text.rfind(is_sep) {
        let dir = if i == 0 {
            text[..1].to_string()
        } else if cfg!(windows) && i == 2 && text.as_bytes().get(1) == Some(&b':') {
            text[..=i].to_string()
        } else {
            text[..i].to_string()
        };
        return (dir, text[i + 1..].to_string());
    }
    (".".into(), text.to_string())
}

pub(crate) fn remote_query_parts(rel_part: &str) -> (String, String) {
    if rel_part.is_empty() {
        return (String::new(), String::new());
    }
    if rel_part.ends_with('/') {
        let dir = rel_part.trim_start_matches('/').trim_end_matches('/');
        return (dir.to_string(), String::new());
    }
    if let Some(i) = rel_part.rfind('/') {
        let dir = rel_part[..i].trim_start_matches('/');
        return (dir.to_string(), rel_part[i + 1..].to_string());
    }
    (String::new(), rel_part.to_string())
}

pub(crate) fn path_query(spec: &Spec, text: &str) -> Option<PathQuery> {
    match spec {
        Spec::Local(_) => {
            let (dir, prefix) = local_query_parts(text);
            let edit_base = text[..text.len() - prefix.len()].to_string();
            Some(PathQuery {
                dir_key: format!("l:{dir}"),
                dir,
                prefix,
                edit_base,
                local: true,
            })
        }
        _ => {
            let base = spec.describe();
            let base = base.trim_end_matches('/');
            let rel_part = if let Some(rel) = text
                .strip_prefix(base)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                rel
            } else if text == base || (spec.is_remote() && text.contains("://")) {
                // Otra URI o el origen sin ruta de archivo: sin sugerencias.
                return None;
            } else {
                text
            };
            let (dir, prefix) = remote_query_parts(rel_part);
            let edit_base = text[..text.len() - prefix.len()].to_string();
            Some(PathQuery {
                dir_key: format!("r:{dir}"),
                dir,
                prefix,
                edit_base,
                local: false,
            })
        }
    }
}

pub(crate) fn sort_path_rows(rows: &mut PathDirRows) {
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
}

pub(crate) fn list_local_dir(dir: &str) -> PathDirRows {
    let mut rows = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            rows.push((name, is_dir));
        }
    }
    sort_path_rows(&mut rows);
    rows
}

pub(crate) fn poll_path_rows(edit: &mut PathEdit) {
    let Some(rx) = edit.sug_rx.clone() else {
        return;
    };
    let received = match rx.lock() {
        Ok(guard) => Some(guard.try_recv()),
        Err(_) => None,
    };
    match received {
        Some(Ok((dir_key, res))) => {
            edit.sug_rx = None;
            if dir_key == edit.sug_dir_key {
                edit.sug_rows = Arc::new(match res {
                    Ok(mut rows) => {
                        sort_path_rows(&mut rows);
                        rows
                    }
                    Err(_) => Vec::new(),
                });
            }
        }
        Some(Err(std::sync::mpsc::TryRecvError::Empty)) => {}
        Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) | None => {
            edit.sug_rx = None;
        }
    }
}

/// Mantiene actualizado el listado del directorio que se está escribiendo.
/// En local se lee al momento; en remoto o git se pide en segundo plano.
pub(crate) fn ensure_path_rows(edit: &mut PathEdit, spec: &Spec, ctx: &egui::Context) -> Option<PathQuery> {
    let query = path_query(spec, &edit.text);
    match &query {
        Some(q) if q.dir_key != edit.sug_dir_key => {
            edit.sug_dir_key = q.dir_key.clone();
            edit.sug_rows = Arc::new(Vec::new());
            edit.sug_rx = None;
            edit.sel = None;
            if q.local {
                edit.sug_rows = Arc::new(list_local_dir(&q.dir));
            } else {
                let (tx, rx) = std::sync::mpsc::channel();
                let spec = spec.clone();
                let dir = q.dir.clone();
                let dir_key = q.dir_key.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    let res = crate::remote::connect(&spec)
                        .and_then(|mut fs| fs.list_dir(Path::new(&dir), &cancel));
                    let _ = tx.send((dir_key, res));
                    ctx.request_repaint();
                });
                edit.sug_rx = Some(Arc::new(std::sync::Mutex::new(rx)));
            }
        }
        None => edit.clear_suggestions(),
        _ => {}
    }
    poll_path_rows(edit);
    query
}

pub(crate) fn path_matches(edit: &PathEdit, query: &PathQuery) -> Vec<PathSuggestion> {
    let prefix = query.prefix.to_lowercase();
    let sep = if query.local {
        std::path::MAIN_SEPARATOR.to_string()
    } else {
        "/".to_string()
    };
    let mut out = Vec::new();
    for (name, is_dir) in edit.sug_rows.iter() {
        if !name.to_lowercase().starts_with(&prefix) {
            continue;
        }
        let full = format!(
            "{}{}{}",
            query.edit_base,
            name,
            if *is_dir { sep.as_str() } else { "" }
        );
        // Si ya se completó exactamente ese archivo no hace falta repetirlo.
        if full == edit.text {
            continue;
        }
        out.push(PathSuggestion {
            name: name.clone(),
            full,
            is_dir: *is_dir,
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out.truncate(10);
    out
}

pub(crate) fn show_path_suggestions(
    ctx: &egui::Context,
    area_id: egui::Id,
    pos: egui::Pos2,
    width: f32,
    matches: &[PathSuggestion],
    selected: Option<usize>,
    palette: &crate::ui::ThemePalette,
) -> Option<String> {
    let mut picked = None;
    egui::Area::new(area_id)
        .movable(false)
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(palette.bg_elevated)
                .stroke(egui::Stroke::new(1.0_f32, palette.border_strong))
                .rounding(4.0)
                .inner_margin(egui::Margin::symmetric(4.0, 3.0))
                .show(ui, |ui| {
                    ui.set_width(width);
                    for (i, sug) in matches.iter().enumerate() {
                        let row = ui.horizontal(|ui| {
                            let (rect, icon_resp) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::click());
                            let (icon, color) = if sug.is_dir {
                                (Icon::FolderClosed, Color32::from_rgb(222, 174, 68))
                            } else {
                                (Icon::File, palette.text_muted)
                            };
                            crate::icons::paint_icon(ui.painter(), rect, icon, color);
                            let label = ui
                                .selectable_label(
                                    selected == Some(i),
                                    RichText::new(elide(&sug.name, 46))
                                        .monospace()
                                        .size(11.5)
                                        .color(palette.text_primary),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            (icon_resp.clicked() || label.clicked(), label)
                        });
                        if row.inner.0 {
                            picked = Some(sug.full.clone());
                        }
                    }
                });
        });
    picked
}

pub(crate) fn elide(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let tail: String = s.chars().skip(n - (max - 1)).collect();
        format!("…{tail}")
    }
}