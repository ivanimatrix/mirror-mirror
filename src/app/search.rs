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

impl App {
    /// Busca carpetas y archivos por nombre o ruta en ambos lados.
    pub(crate) fn search_matches(
        &self,
        query: &str,
        use_regex: bool,
        exact: bool,
    ) -> (Vec<SearchMatch>, Option<String>) {
        let raw = query.trim();
        if raw.is_empty() {
            return (Vec::new(), None);
        }
        // Matcher común para entradas comparadas y filas del árbol.
        type Matcher = Box<dyn Fn(&str, &str) -> bool>;
        let matcher: Matcher = if use_regex {
            let pattern = if exact {
                format!("^(?:{raw})$", raw = raw)
            } else {
                raw.to_string()
            };
            match regex::RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
            {
                Ok(re) => {
                    Box::new(move |name: &str, full: &str| re.is_match(name) || re.is_match(full))
                }
                Err(e) => return (Vec::new(), Some(crate::trf!("Expresión regular inválida: {e}", e = e))),
            }
        } else {
            let q = raw.to_lowercase();
            Box::new(move |name: &str, full: &str| {
                let (n, f) = (name.to_lowercase(), full.to_lowercase());
                if exact {
                    n == q
                } else {
                    n.contains(&q) || f.contains(&q)
                }
            })
        };

        let mut found: BTreeMap<PathBuf, SearchMatch> = BTreeMap::new();
        if !self.entries.is_empty() {
            for (i, e) in self.entries.iter().enumerate() {
                let name = e
                    .rel
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let full = e.rel.to_string_lossy().to_string();
                if matcher(&name, &full) {
                    found.insert(
                        e.rel.clone(),
                        SearchMatch {
                            rel: e.rel.clone(),
                            is_dir: e.is_dir,
                            left: e.left.is_some(),
                            right: e.right.is_some(),
                            entry: Some(i),
                        },
                    );
                }
            }
        } else {
            // Modo árbol: las filas ya cargadas de cada panel.
            for (left, rows) in [(true, &self.tree_l.rows), (false, &self.tree_r.rows)] {
                for r in rows {
                    let name = r
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let full = r.rel.to_string_lossy().to_string();
                    if matcher(&name, &full) {
                        let m = found.entry(r.rel.clone()).or_insert(SearchMatch {
                            rel: r.rel.clone(),
                            is_dir: r.is_dir,
                            left: false,
                            right: false,
                            entry: None,
                        });
                        if left {
                            m.left = true;
                        } else {
                            m.right = true;
                        }
                    }
                }
            }
        }
        (found.into_values().collect(), None)
    }

    /// Cierra el buscador y centra los paneles en el elemento elegido.
    pub(crate) fn focus_on_match(&mut self, m: &SearchMatch) {
        if let Some(idx) = m.entry {
            if let Some(e) = self.entries.get(idx) {
                // Quita el plegado de los ancestros y relaja filtros si hacía falta.
                let rel = e.rel.clone();
                self.collapsed.retain(|p| !rel.starts_with(p));
                if !side_matches(e, self.diff_side) {
                    self.diff_side = DiffSide::Both;
                }
                if self.only_diff && !e.has_diff {
                    self.only_diff = false;
                }
                self.tree_l.hide_gitignored = false;
                self.tree_r.hide_gitignored = false;
            }
            self.selected.clear();
            self.selected.insert(idx);
            self.last_clicked = Some(idx);
            self.scroll_to_entry = Some(idx);
            self.tree_mode = false;
        } else {
            // El árbol debe poder mostrar el resultado aunque hubiera un filtro
            // local o estuviera oculto por .gitignore.
            self.tree_filter.clear();
            self.tree_l.hide_gitignored = false;
            self.tree_r.hide_gitignored = false;
            self.tree_selected.clear();
            self.tree_selected.insert(m.rel.clone());
            for (left, tree) in [(true, &mut self.tree_l), (false, &mut self.tree_r)] {
                if (left && m.left) || (!left && m.right) {
                    let mut parent = m.rel.parent();
                    while let Some(p) = parent {
                        if p.as_os_str().is_empty() {
                            break;
                        }
                        tree.expanded.insert(p.to_path_buf());
                        parent = p.parent();
                    }
                    tree.scroll_to = Some(m.rel.clone());
                }
            }
        }
        self.msg = crate::trf!("Encontrado: {}", _0 = m.rel.display());
    }
}
