//! Presentación de la comparación estructural por nodos (JSON/YAML/TOML/XML)
//! y de la comparación tabular de CSV/TSV. Ambas son vistas de solo lectura
//! que consumen los modelos de `structured_tree` y `csv_table`; la comparación
//! textual original sigue disponible al desactivarlas.

use super::{DiffAction, DiffView};
use crate::csv_table::{CellKind, RowKind};
use crate::structured_tree::{NodeDiff, NodeKind};
use eframe::egui::{self, RichText, Ui};
use egui_extras::{Column, TableBuilder};

pub(super) fn paint_structured(
    ui: &mut Ui,
    d: &mut DiffView,
    palette: &crate::ui::ThemePalette,
) -> DiffAction {
    if d.structural {
        if let Some(tree) = d.struct_diff.clone() {
            paint_tree(ui, &tree, palette);
        }
    } else if d.csv_table {
        paint_csv(ui, d, palette);
    }
    DiffAction::default()
}

// ───────────────────────── Árbol estructural ─────────────────────────

fn kind_color(kind: NodeKind, palette: &crate::ui::ThemePalette) -> egui::Color32 {
    match kind {
        NodeKind::Added => palette.diff_add_fg,
        NodeKind::Removed => palette.diff_del_fg,
        NodeKind::Changed => palette.diff_mod_fg,
        NodeKind::Unchanged => palette.text_muted,
    }
}

fn kind_marker(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Added => "+",
        NodeKind::Removed => "-",
        NodeKind::Changed => "≠",
        NodeKind::Unchanged => " ",
    }
}

/// Más nodos que esto no se dibujan de golpe (egui no virtualiza el árbol):
/// se ofrece la comparación textual, que sí está virtualizada.
const MAX_STRUCT_NODES: usize = 20_000;

fn paint_tree(ui: &mut Ui, tree: &NodeDiff, palette: &crate::ui::ThemePalette) {
    if tree.total_nodes() > MAX_STRUCT_NODES {
        ui.label(
            RichText::new(format!(
                "La estructura tiene demasiados nodos ({}). Desactiva «Por nodos» para usar la comparación textual, que está virtualizada.",
                tree.total_nodes()
            ))
            .color(palette.diff_mod_fg),
        );
        return;
    }
    let (a, r, c) = tree.counts();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("+{a}")).color(palette.diff_add_fg));
        ui.label(RichText::new(format!("-{r}")).color(palette.diff_del_fg));
        ui.label(RichText::new(format!("≠{c}")).color(palette.diff_mod_fg));
        ui.label(
            RichText::new("nodos · vista estructural de solo lectura · clic para expandir/contraer")
                .weak()
                .size(12.0),
        );
    });
    ui.add_space(2.0);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            paint_node(ui, tree, palette);
        });
}

fn paint_node(ui: &mut Ui, node: &NodeDiff, palette: &crate::ui::ThemePalette) {
    let color = kind_color(node.kind, palette);
    let marker = kind_marker(node.kind);
    let label = node.label();
    if node.children.is_empty() {
        let text = match node.kind {
            NodeKind::Changed => format!(
                "{marker} {label}: {} → {}",
                node.left.as_deref().unwrap_or("∅"),
                node.right.as_deref().unwrap_or("∅")
            ),
            NodeKind::Added => format!("{marker} {label}: {}", node.right.as_deref().unwrap_or("")),
            NodeKind::Removed => format!("{marker} {label}: {}", node.left.as_deref().unwrap_or("")),
            NodeKind::Unchanged => format!("{label}: {}", node.left.as_deref().unwrap_or("")),
        };
        let mut rich = RichText::new(text).monospace().size(12.5).color(color);
        if node.kind == NodeKind::Unchanged {
            rich = rich.weak();
        }
        let resp = ui.label(rich);
        resp.on_hover_text(&node.path);
        return;
    }
    let summary = node
        .right
        .as_deref()
        .or(node.left.as_deref())
        .unwrap_or("");
    let head = format!("{marker} {label} {summary}");
    let rich = RichText::new(head).monospace().size(12.5).color(color);
    let resp = egui::CollapsingHeader::new(rich)
        .id_salt(&node.path)
        .default_open(node.has_changes)
        .show(ui, |ui| {
            for ch in &node.children {
                paint_node(ui, ch, palette);
            }
        });
    resp.header_response.on_hover_text(&node.path);
}

// ───────────────────────── Tabla CSV ─────────────────────────

fn paint_csv(ui: &mut Ui, d: &mut DiffView, palette: &crate::ui::ThemePalette) {
    let Some(cd) = d.csv_diff.clone() else {
        return;
    };
    // Selector de columnas clave (una o varias).
    let mut keys = d.csv_keys.clone();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Columnas clave:").strong());
        let summary = if keys.is_empty() {
            "(por posición)".to_string()
        } else {
            keys.iter()
                .map(|&i| cd.columns.get(i).cloned().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(", ")
        };
        egui::ComboBox::from_id_salt(ui.id().with("csv_key_cols"))
            .selected_text(summary)
            .show_ui(ui, |ui| {
                for (i, col) in cd.columns.iter().enumerate() {
                    let mut on = keys.contains(&i);
                    if ui.checkbox(&mut on, col).changed() {
                        if on {
                            keys.push(i);
                        } else {
                            keys.retain(|&k| k != i);
                        }
                    }
                }
            });
        ui.label(RichText::new(format!("+{}", cd.added)).color(palette.diff_add_fg));
        ui.label(RichText::new(format!("-{}", cd.removed)).color(palette.diff_del_fg));
        ui.label(RichText::new(format!("≠{}", cd.changed)).color(palette.diff_mod_fg));
        ui.label(
            RichText::new("registros · vista tabular de solo lectura")
                .weak()
                .size(12.0),
        );
    });
    if keys != d.csv_keys {
        d.set_csv_keys(keys);
        return;
    }
    ui.add_space(2.0);
    let mut table = TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(56.0).at_least(40.0).clip(true));
    for _ in &cd.columns {
        table = table.column(Column::initial(170.0).at_least(80.0).clip(true));
    }
    table
        .header(22.0, |mut header| {
            header.col(|ui| {
                ui.strong(RichText::new("Estado").size(11.0));
            });
            for (i, col) in cd.columns.iter().enumerate() {
                header.col(|ui| {
                    if cd.key_cols.contains(&i) {
                        ui.label(
                            RichText::new("🔑")
                                .size(10.0)
                                .color(palette.accent),
                        );
                    }
                    ui.strong(RichText::new(col).size(11.0));
                });
            }
        })
        .body(|body| {
            body.rows(22.0, cd.rows.len(), |mut row| {
                let r = &cd.rows[row.index()];
                row.col(|ui| {
                    let (marker, color) = match r.kind {
                        RowKind::Same => ("=", palette.text_muted),
                        RowKind::Added => ("+", palette.diff_add_fg),
                        RowKind::Removed => ("-", palette.diff_del_fg),
                        RowKind::Changed => ("≠", palette.diff_mod_fg),
                    };
                    let mut text = RichText::new(marker).monospace().color(color);
                    if r.dup {
                        text = text.strong();
                    }
                    ui.label(text).on_hover_text(if r.dup {
                        format!("clave duplicada: {}", r.key)
                    } else {
                        r.key.clone()
                    });
                });
                for i in 0..cd.columns.len() {
                    row.col(|ui| {
                        let lv = r.left.as_ref().and_then(|v| v.get(i)).map(String::as_str);
                        let rv = r.right.as_ref().and_then(|v| v.get(i)).map(String::as_str);
                        let kind = r.cells.get(i).copied().unwrap_or(CellKind::Same);
                        let (text, color) = match kind {
                            CellKind::Same => (
                                lv.or(rv).unwrap_or("").to_string(),
                                palette.text_primary,
                            ),
                            CellKind::Changed => (
                                format!("{} → {}", lv.unwrap_or("∅"), rv.unwrap_or("∅")),
                                palette.diff_mod_fg,
                            ),
                            CellKind::Added => (
                                rv.unwrap_or("").to_string(),
                                palette.diff_add_fg,
                            ),
                            CellKind::Removed => (
                                lv.unwrap_or("").to_string(),
                                palette.diff_del_fg,
                            ),
                        };
                        ui.label(RichText::new(text).monospace().size(12.0).color(color));
                    });
                }
            });
        });
}
