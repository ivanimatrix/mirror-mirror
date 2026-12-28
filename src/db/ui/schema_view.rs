//! Visor del DDL canónico con diferencias lado a lado y resaltado SQL.
//!
//! Reutiliza `similar` para alinear las líneas y `syntect` (a través del
//! módulo [`crate::highlight`]) para colorear el SQL. Solo se dibujan las filas
//! visibles, así que un esquema grande no bloquea la interfaz.

use std::sync::Arc;

use std::time::{Duration, Instant};

use eframe::egui::{
    self, text::LayoutJob, Align, Color32, FontId, RichText, TextFormat, Ui, UiBuilder,
};
use similar::{capture_diff_slices_deadline, Algorithm, DiffOp};

use crate::db::diff::SchemaDiffResult;
use crate::highlight::{self, Highlighted, Span};

const ROW_H: f32 = 18.0;
const GUTTER_W: f32 = 38.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SchemaMode {
    #[default]
    SideBySide,
    Unified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Equal,
    Added,
    Removed,
    Changed,
    Empty,
}

impl RowKind {
    fn background(self, palette: &crate::ui::ThemePalette) -> Color32 {
        match self {
            RowKind::Added => palette.diff_add_bg,
            RowKind::Removed => palette.diff_del_bg,
            RowKind::Changed => palette.diff_mod_bg,
            RowKind::Equal | RowKind::Empty => Color32::TRANSPARENT,
        }
    }

    /// Signo de gutter: `+` añadida, `-` eliminada, `~` modificada.
    fn sign(self, palette: &crate::ui::ThemePalette) -> (&'static str, Color32) {
        match self {
            RowKind::Added => ("+", palette.diff_add_fg),
            RowKind::Removed => ("-", palette.diff_del_fg),
            RowKind::Changed => ("~", palette.diff_mod_fg),
            RowKind::Equal | RowKind::Empty => (" ", palette.text_muted),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct AlignedRow {
    left: Option<usize>,
    right: Option<usize>,
    left_kind: RowKind,
    right_kind: RowKind,
}

/// Estado del visor de esquema.
pub struct SchemaViewState {
    left_lines: Vec<String>,
    right_lines: Vec<String>,
    unified_lines: Vec<String>,
    rows: Vec<AlignedRow>,
    hl_left: Option<Highlighted>,
    hl_right: Option<Highlighted>,
    hl_unified: Option<Highlighted>,
    mode: SchemaMode,
    summary: String,
}

impl SchemaViewState {
    pub fn new(result: &SchemaDiffResult, mode: SchemaMode) -> Self {
        let left_lines = result
            .left_ddl
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let right_lines = result
            .right_ddl
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let left_refs = left_lines.iter().map(String::as_str).collect::<Vec<_>>();
        let right_refs = right_lines.iter().map(String::as_str).collect::<Vec<_>>();
        let rows = align_lines(&left_refs, &right_refs);

        let unified = result.unified_diff();
        let unified_lines = unified.lines().map(str::to_string).collect::<Vec<_>>();

        let left_changes = result.only_left_tables().len();
        let right_changes = result.only_right_tables().len();
        let modified = result.modified_tables().len();
        let summary = if result.is_equal() {
            crate::i18n::tr("No hay diferencias en esta tabla.").to_string()
        } else {
            crate::trf!("{modified} modificada(s) | {left_changes} solo a la izquierda | {right_changes} solo a la derecha", modified = modified, left_changes = left_changes, right_changes = right_changes)
        };

        Self {
            hl_left: highlight::highlight(&result.left_ddl, "esquema.sql"),
            hl_right: highlight::highlight(&result.right_ddl, "esquema.sql"),
            hl_unified: highlight::highlight(&unified, "esquema.sql"),
            left_lines,
            right_lines,
            unified_lines,
            rows,
            mode,
            summary,
        }
    }

    /// Modo de visualización actual (lado a lado o unificado).
    pub fn mode(&self) -> SchemaMode {
        self.mode
    }

    /// Resumen de una línea con el estado del diff.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let palette = crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
            crate::ui::ThemeMode::Dark
        } else {
            crate::ui::ThemeMode::Light
        });
        egui::Frame::none()
            .fill(palette.bg_chrome)
            .inner_margin(egui::Margin::symmetric(6.0, 3.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut self.mode,
                        SchemaMode::SideBySide,
                        RichText::new(crate::i18n::tr("Side-by-Side")).size(11.0),
                    );
                    ui.selectable_value(
                        &mut self.mode,
                        SchemaMode::Unified,
                        RichText::new(crate::i18n::tr("Unified")).size(11.0),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(&self.summary)
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                });
            });
        ui.add_space(2.0);
        match self.mode {
            SchemaMode::SideBySide => self.show_side_by_side(ui, &palette),
            SchemaMode::Unified => self.show_unified(ui, &palette),
        }
    }

    fn show_side_by_side(&self, ui: &mut Ui, palette: &crate::ui::ThemePalette) {
        let dark = ui.visuals().dark_mode;
        let total_w = ui.available_width();
        let pane_w = ((total_w - 8.0) / 2.0).max(180.0);
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, self.rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(row) = self.rows.get(index) else {
                        continue;
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        paint_pane(
                            ui,
                            pane_w,
                            row.left,
                            row.left_kind,
                            &self.left_lines,
                            self.hl_left.as_ref(),
                            dark,
                            palette,
                        );
                        ui.add_space(8.0);
                        paint_pane(
                            ui,
                            pane_w,
                            row.right,
                            row.right_kind,
                            &self.right_lines,
                            self.hl_right.as_ref(),
                            dark,
                            palette,
                        );
                    });
                }
            });
    }

    fn show_unified(&self, ui: &mut Ui, palette: &crate::ui::ThemePalette) {
        let dark = ui.visuals().dark_mode;
        let total_w = (ui.available_width() - 8.0).max(180.0);
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, self.unified_lines.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(line) = self.unified_lines.get(index) else {
                        continue;
                    };
                    let kind = if line.starts_with("+++") || line.starts_with("---") {
                        RowKind::Equal
                    } else if line.starts_with('+') {
                        RowKind::Added
                    } else if line.starts_with('-') {
                        RowKind::Removed
                    } else if line.starts_with("@@") {
                        RowKind::Changed
                    } else {
                        RowKind::Equal
                    };
                    paint_pane(
                        ui,
                        total_w,
                        Some(index),
                        kind,
                        &self.unified_lines,
                        self.hl_unified.as_ref(),
                        dark,
                        palette,
                    );
                }
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_pane(
    ui: &mut Ui,
    width: f32,
    line_index: Option<usize>,
    kind: RowKind,
    lines: &[String],
    highlighted: Option<&Highlighted>,
    dark: bool,
    palette: &crate::ui::ThemePalette,
) {
    let text_w = (width - GUTTER_W - 24.0).max(40.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, ROW_H), egui::Sense::hover());
    let background = kind.background(palette);
    if background != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, 0.0, background);
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(4.0, 0.0)))
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 4.0;
    let number = line_index
        .map(|index| format!("{:>4}", index + 1))
        .unwrap_or_default();
    child.add_sized(
        [GUTTER_W - 6.0, ROW_H],
        egui::Label::new(
            RichText::new(number)
                .monospace()
                .size(10.5)
                .color(palette.text_muted),
        ),
    );
    let (sign, sign_color) = kind.sign(palette);
    child.add_sized(
        [12.0, ROW_H],
        egui::Label::new(
            RichText::new(sign)
                .monospace()
                .size(11.0)
                .strong()
                .color(sign_color),
        ),
    );
    let Some(index) = line_index else {
        return;
    };
    let text = lines.get(index).map(String::as_str).unwrap_or("");
    let job = code_job(
        highlighted.and_then(|highlight| highlight.lines.get(index)),
        text,
        text_w,
        dark,
        palette.text_primary,
    );
    child
        .add(egui::Label::new(job).truncate())
        .on_hover_text(text);
}

fn code_job(
    spans: Option<&Arc<Vec<Span>>>,
    text: &str,
    max_width: f32,
    dark: bool,
    fallback: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_width;
    job.wrap.break_anywhere = false;
    let font = FontId::monospace(12.0);
    match spans {
        Some(spans) => {
            for span in spans.iter() {
                job.append(
                    &span.text,
                    0.0,
                    TextFormat {
                        font_id: font.clone(),
                        color: if dark { span.dark } else { span.light },
                        ..Default::default()
                    },
                );
            }
        }
        None => {
            job.append(
                text,
                0.0,
                TextFormat {
                    font_id: font,
                    color: fallback,
                    ..Default::default()
                },
            );
        }
    }
    job
}

fn align_lines(left: &[&str], right: &[&str]) -> Vec<AlignedRow> {
    let mut rows = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(300);
    for op in capture_diff_slices_deadline(Algorithm::Myers, left, right, Some(deadline)) {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for offset in 0..len {
                    rows.push(AlignedRow {
                        left: Some(old_index + offset),
                        right: Some(new_index + offset),
                        left_kind: RowKind::Equal,
                        right_kind: RowKind::Equal,
                    });
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                for offset in 0..old_len {
                    rows.push(AlignedRow {
                        left: Some(old_index + offset),
                        right: None,
                        left_kind: RowKind::Removed,
                        right_kind: RowKind::Empty,
                    });
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for offset in 0..new_len {
                    rows.push(AlignedRow {
                        left: None,
                        right: Some(new_index + offset),
                        left_kind: RowKind::Empty,
                        right_kind: RowKind::Added,
                    });
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let paired = old_len.min(new_len);
                for offset in 0..paired {
                    rows.push(AlignedRow {
                        left: Some(old_index + offset),
                        right: Some(new_index + offset),
                        left_kind: RowKind::Changed,
                        right_kind: RowKind::Changed,
                    });
                }
                for offset in paired..old_len {
                    rows.push(AlignedRow {
                        left: Some(old_index + offset),
                        right: None,
                        left_kind: RowKind::Removed,
                        right_kind: RowKind::Empty,
                    });
                }
                for offset in paired..new_len {
                    rows.push(AlignedRow {
                        left: None,
                        right: Some(new_index + offset),
                        left_kind: RowKind::Empty,
                        right_kind: RowKind::Added,
                    });
                }
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::diff::diff_schemas;
    use crate::db::model::{CanonicalType, Column, DbEngine, Index, SchemaMeta, Table, TableKind};
    use std::collections::BTreeMap;

    fn schema(ddl: &str) -> SchemaMeta {
        let mut tables = BTreeMap::new();
        tables.insert(
            "users".to_string(),
            Table {
                name: "users".to_string(),
                kind: TableKind::Table,
                columns: vec![Column {
                    name: "id".to_string(),
                    ordinal: 1,
                    data_type: CanonicalType::Int64,
                    nullable: false,
                    default: None,
                    primary_key_position: 1,
                }],
                indexes: BTreeMap::<String, Index>::new(),
                constraints: BTreeMap::new(),
                extras: crate::db::model::TableExtras::default(),
                definition: Some(ddl.to_string()),
            },
        );
        SchemaMeta {
            engine: DbEngine::Sqlite,
            schema: "main".to_string(),
            tables,
        }
    }

    #[test]
    fn alinea_lineas_iguales_y_cambiadas() {
        let left = vec!["a", "b", "c"];
        let right = vec!["a", "B", "c", "d"];
        let rows = align_lines(&left, &right);
        assert_eq!(rows.first().map(|row| row.left), Some(Some(0)));
        assert!(rows.iter().any(|row| row.left_kind == RowKind::Changed));
        assert!(rows.iter().any(|row| row.right_kind == RowKind::Added));
    }

    #[test]
    fn resumen_de_esquemas_iguales() {
        let left = schema("CREATE TABLE users (id INT64 NOT NULL PRIMARY KEY);");
        let right = schema("CREATE TABLE users (id INT64 NOT NULL PRIMARY KEY);");
        let view = SchemaViewState::new(&diff_schemas(&left, &right), SchemaMode::SideBySide);
        assert!(view.summary().contains("No hay diferencias"));
        assert!(view.rows() > 0);
    }

    #[test]
    fn visor_se_dibuja_sin_panico() {
        let left = schema("CREATE TABLE users (id INT64 NOT NULL PRIMARY KEY);");
        let right = schema("CREATE TABLE users (id INT64 NOT NULL, email TEXT, PRIMARY KEY (id));");
        let mut view = SchemaViewState::new(&diff_schemas(&left, &right), SchemaMode::Unified);
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                view.show(ui);
            });
        });
    }
}
