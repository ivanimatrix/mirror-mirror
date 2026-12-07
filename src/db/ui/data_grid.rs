//! Grilla virtualizada de diferencias de filas.
//!
//! Usa `egui_extras::TableBuilder` con altura de fila fija: solo se construyen
//! las celdas de las filas visibles. Los filtros operan sobre índices ya
//! calculados, no sobre una copia de las filas.

use chrono::{DateTime, Utc};
use eframe::egui::{self, Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};

use crate::db::diff::{ChecksumStats, DataDiffPlan, DiffStats, RowDiff};
use crate::db::model::{CanonicalType, CanonicalValue};

/// Filtro de la grilla.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffFilter {
    #[default]
    All,
    LeftOnly,
    RightOnly,
    Modified,
}

impl DiffFilter {
    pub fn label(self) -> &'static str {
        match self {
            DiffFilter::All => "Todas",
            DiffFilter::LeftOnly => "Solo izquierda",
            DiffFilter::RightOnly => "Solo derecha",
            DiffFilter::Modified => "Modificadas",
        }
    }

    fn matches(self, diff: &RowDiff) -> bool {
        match self {
            DiffFilter::All => true,
            DiffFilter::LeftOnly => matches!(diff, RowDiff::LeftOnly(_)),
            DiffFilter::RightOnly => matches!(diff, RowDiff::RightOnly(_)),
            DiffFilter::Modified => matches!(diff, RowDiff::Modified { .. }),
        }
    }
}

/// Acciones que la grilla pide al orquestador.
#[derive(Debug, Clone, Copy, Default)]
pub struct DataGridAction {
    pub generate_script: bool,
}

/// Estado de la grilla de datos.
pub struct DataGridState {
    pub plan: Option<DataDiffPlan>,
    pub rows: Vec<RowDiff>,
    pub filter: DiffFilter,
    visible: Vec<usize>,
    left_only: usize,
    right_only: usize,
    modified: usize,
    pub stats: DiffStats,
    pub checksum: Option<ChecksumStats>,
    pub finished: bool,
}

impl Default for DataGridState {
    fn default() -> Self {
        Self {
            plan: None,
            rows: Vec::new(),
            filter: DiffFilter::All,
            visible: Vec::new(),
            left_only: 0,
            right_only: 0,
            modified: 0,
            stats: DiffStats::default(),
            checksum: None,
            finished: false,
        }
    }
}

impl DataGridState {
    /// Reinicia la grilla para una nueva comparación.
    pub fn clear(&mut self, plan: Option<DataDiffPlan>) {
        self.plan = plan;
        self.rows.clear();
        self.visible.clear();
        self.filter = DiffFilter::All;
        self.left_only = 0;
        self.right_only = 0;
        self.modified = 0;
        self.stats = DiffStats::default();
        self.checksum = None;
        self.finished = false;
    }

    /// Añade un lote recibido del motor de data diff.
    pub fn push_rows(&mut self, rows: Vec<RowDiff>) {
        for diff in rows {
            match &diff {
                RowDiff::LeftOnly(_) => self.left_only += 1,
                RowDiff::RightOnly(_) => self.right_only += 1,
                RowDiff::Modified { .. } => self.modified += 1,
            }
            let index = self.rows.len();
            if self.filter.matches(&diff) {
                self.visible.push(index);
            }
            self.rows.push(diff);
        }
    }

    pub fn finish(&mut self, stats: DiffStats) {
        self.stats = stats;
        self.finished = true;
    }

    /// Cambia el filtro y recalcula los índices visibles.
    pub fn set_filter(&mut self, filter: DiffFilter) {
        if filter == self.filter {
            return;
        }
        self.filter = filter;
        self.visible.clear();
        self.visible.extend(
            self.rows
                .iter()
                .enumerate()
                .filter(|(_, diff)| filter.matches(diff))
                .map(|(index, _)| index),
        );
    }

    pub fn total(&self) -> usize {
        self.rows.len()
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    /// Fila real correspondiente a una posición visible.
    pub fn real_index(&self, visible_index: usize) -> Option<usize> {
        self.visible.get(visible_index).copied()
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        (self.left_only, self.right_only, self.modified)
    }

    pub fn show(&mut self, ui: &mut Ui) -> DataGridAction {
        let mut action = DataGridAction::default();
        let (columns, key_names) = match self.plan.as_ref() {
            Some(plan) => (
                plan.columns.clone(),
                plan.key
                    .iter()
                    .map(|key| key.name.clone())
                    .collect::<Vec<_>>(),
            ),
            None => {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label("Elige una tabla en la pestaña «Esquema» para comparar sus datos.");
                });
                return action;
            }
        };

        ui.horizontal_wrapped(|ui| {
            let mut filter = self.filter;
            egui::ComboBox::from_id_salt("db-diff-filter")
                .selected_text(format!("{} ({})", self.filter.label(), self.visible.len()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut filter,
                        DiffFilter::All,
                        format!("Todas ({})", self.total()),
                    );
                    ui.selectable_value(
                        &mut filter,
                        DiffFilter::LeftOnly,
                        format!("Solo izquierda ({})", self.left_only),
                    );
                    ui.selectable_value(
                        &mut filter,
                        DiffFilter::RightOnly,
                        format!("Solo derecha ({})", self.right_only),
                    );
                    ui.selectable_value(
                        &mut filter,
                        DiffFilter::Modified,
                        format!("Modificadas ({})", self.modified),
                    );
                });
            if filter != self.filter {
                self.set_filter(filter);
            }
            ui.separator();
            let (left_only, right_only, modified) = self.counts();
            ui.label(
                RichText::new(format!("Izq: {left_only}"))
                    .size(11.0)
                    .color(red(ui)),
            );
            ui.label(
                RichText::new(format!("Der: {right_only}"))
                    .size(11.0)
                    .color(green(ui)),
            );
            ui.label(
                RichText::new(format!("Mod: {modified}"))
                    .size(11.0)
                    .color(amber(ui)),
            );
            ui.separator();
            if self.finished {
                ui.label(
                    RichText::new(format!("Idénticas: {}", self.stats.identical_rows))
                        .size(11.0)
                        .weak(),
                );
            } else {
                ui.spinner();
                ui.label(RichText::new("Comparando…").size(11.0).weak());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(self.finished, egui::Button::new("Generar Script SQL"))
                    .on_hover_text("Genera DDL + DML en una transacción, sin ejecutarlo.")
                    .clicked()
                {
                    action.generate_script = true;
                }
            });
        });
        if let Some(checksum) = self.checksum {
            ui.label(
                RichText::new(format!(
                    "Checksum: izquierda {} filas | derecha {} filas | {}",
                    checksum.left_count,
                    checksum.right_count,
                    if checksum.equal {
                        "iguales"
                    } else {
                        "distintas"
                    }
                ))
                .weak()
                .size(11.0),
            );
        }
        if let Some(plan) = self.plan.as_ref() {
            if !plan.excluded_left.is_empty() || !plan.excluded_right.is_empty() {
                let left = if plan.excluded_left.is_empty() {
                    "-".to_string()
                } else {
                    plan.excluded_left.join(", ")
                };
                let right = if plan.excluded_right.is_empty() {
                    "-".to_string()
                } else {
                    plan.excluded_right.join(", ")
                };
                ui.label(
                    RichText::new(format!(
                        "Columnas excluidas | solo izquierda: {left} | solo derecha: {right}"
                    ))
                    .weak()
                    .size(10.5),
                );
            }
        }
        ui.add_space(4.0);

        if self.visible.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                if !self.rows.is_empty() {
                    ui.label("Ninguna fila coincide con el filtro.");
                } else if self.checksum.is_some_and(|checksum| !checksum.equal) {
                    ui.label(
                        "El checksum detecta diferencias, pero la tabla no tiene una clave única para detallarlas.",
                    );
                } else {
                    ui.label("No hay diferencias de datos en esta tabla.");
                }
            });
            return action;
        }

        let row_height = 24.0;
        let mut table = TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(112.0).at_least(86.0).clip(true));
        for _ in &columns {
            table = table.column(Column::initial(170.0).at_least(90.0).clip(true));
        }
        let visible_len = self.visible.len();
        table
            .header(22.0, |mut header| {
                header.col(|ui| {
                    ui.strong("Estado");
                });
                for column in &columns {
                    header.col(|ui| {
                        let is_key = key_names.iter().any(|name| name == &column.name);
                        let text = if is_key {
                            format!("[PK] {}", column.name)
                        } else {
                            column.name.clone()
                        };
                        ui.strong(text);
                    });
                }
            })
            .body(|body| {
                body.rows(row_height, visible_len, |mut row| {
                    let visible_index = row.index();
                    let Some(real_index) = self.real_index(visible_index) else {
                        return;
                    };
                    let Some(diff) = self.rows.get(real_index) else {
                        return;
                    };
                    row.col(|ui| {
                        paint_status(ui, diff);
                    });
                    for (column_index, column) in columns.iter().enumerate() {
                        row.col(|ui| {
                            paint_cell(ui, diff, column_index, column);
                        });
                    }
                });
            });
        action
    }
}

fn paint_status(ui: &mut Ui, diff: &RowDiff) {
    let (text, color) = match diff {
        RowDiff::LeftOnly(_) => ("Solo izquierda", red(ui)),
        RowDiff::RightOnly(_) => ("Solo derecha", green(ui)),
        RowDiff::Modified { .. } => ("Modificada", amber(ui)),
    };
    ui.label(RichText::new(text).size(11.0).color(color));
}

fn paint_cell(
    ui: &mut Ui,
    diff: &RowDiff,
    column_index: usize,
    column: &crate::db::diff::DiffColumn,
) {
    ui.spacing_mut().item_spacing.x = 3.0;
    match diff {
        RowDiff::LeftOnly(row) => {
            if let Some(value) = row.values.get(column_index) {
                paint_value(ui, value, &column.left_type);
            }
        }
        RowDiff::RightOnly(row) => {
            if let Some(value) = row.values.get(column_index) {
                paint_value(ui, value, &column.right_type);
            }
        }
        RowDiff::Modified {
            left,
            right,
            diff_cols,
            ..
        } => {
            if diff_cols.contains(&(column_index as u16)) {
                let left_value = left.values.get(column_index);
                let right_value = right.values.get(column_index);
                ui.horizontal(|ui| {
                    if let Some(value) = left_value {
                        ui.label(
                            RichText::new(format_value(value, &column.left_type))
                                .size(11.0)
                                .color(red(ui)),
                        );
                    }
                    ui.label(RichText::new("->").size(11.0).weak());
                    if let Some(value) = right_value {
                        ui.label(
                            RichText::new(format_value(value, &column.right_type))
                                .size(11.0)
                                .color(green(ui)),
                        );
                    }
                });
            } else if let Some(value) = left.values.get(column_index) {
                paint_value(ui, value, &column.left_type);
            }
        }
    }
}

fn paint_value(ui: &mut Ui, value: &CanonicalValue, data_type: &CanonicalType) {
    let text = format_value(value, data_type);
    let mut rich = RichText::new(text).size(11.0);
    if matches!(value, CanonicalValue::Null) {
        rich = rich.weak().italics();
    }
    ui.label(rich);
}

/// Representación legible y acotada de un valor canónico.
pub fn format_value(value: &CanonicalValue, data_type: &CanonicalType) -> String {
    match value {
        CanonicalValue::Null => "NULL".to_string(),
        CanonicalValue::Bool(value) => {
            if *value {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        CanonicalValue::Int(value) => value.to_string(),
        CanonicalValue::Decimal(value) => value.to_string(),
        CanonicalValue::FloatBits(bits) => {
            let value = f64::from_bits(*bits);
            if value.is_nan() {
                "NaN".to_string()
            } else if value.is_infinite() {
                if value.is_sign_negative() {
                    "-inf".to_string()
                } else {
                    "inf".to_string()
                }
            } else {
                format!("{value}")
            }
        }
        CanonicalValue::Text(text) => truncate(&text.replace(['\n', '\r'], "\\n"), 240),
        CanonicalValue::Bytes(bytes) => {
            if bytes.is_empty() {
                "0x".to_string()
            } else {
                let shown = bytes
                    .iter()
                    .take(24)
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                if bytes.len() > 24 {
                    format!("0x{shown}… ({} bytes)", bytes.len())
                } else {
                    format!("0x{shown}")
                }
            }
        }
        CanonicalValue::LargeBlob { byte_len, .. } => {
            format!("<BLOB {byte_len} bytes>")
        }
        CanonicalValue::TimestampMicros(micros) => format_temporal(*micros, data_type),
    }
}

fn format_temporal(micros: i64, data_type: &CanonicalType) -> String {
    if matches!(data_type, CanonicalType::Time) {
        return format_time_micros(micros);
    }
    let Some(instant) = DateTime::<Utc>::from_timestamp_micros(micros) else {
        return micros.to_string();
    };
    match data_type {
        CanonicalType::Date => instant.format("%Y-%m-%d").to_string(),
        _ => instant.format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
    }
}

fn format_time_micros(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let absolute = micros.unsigned_abs();
    let hours = absolute / 3_600_000_000;
    let minutes = (absolute / 60_000_000) % 60;
    let seconds = (absolute / 1_000_000) % 60;
    let fraction = absolute % 1_000_000;
    format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{fraction:06}")
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut out = String::new();
    for _ in 0..max_chars {
        match chars.next() {
            Some(ch) => out.push(ch),
            None => return out,
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn red(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(255, 130, 130)
    } else {
        Color32::from_rgb(190, 40, 40)
    }
}

fn green(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(110, 210, 150)
    } else {
        Color32::from_rgb(20, 130, 70)
    }
}

fn amber(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(235, 190, 90)
    } else {
        Color32::from_rgb(150, 105, 10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::diff::{DataDiffOptions, DiffColumn, DiffMode, KeyColumn, StreamRow};

    fn plan() -> DataDiffPlan {
        DataDiffPlan {
            left_schema: "main".to_string(),
            right_schema: "main".to_string(),
            left_table: "users".to_string(),
            right_table: "users".to_string(),
            columns: vec![
                DiffColumn {
                    name: "id".to_string(),
                    left_type: CanonicalType::Int64,
                    right_type: CanonicalType::Int64,
                },
                DiffColumn {
                    name: "name".to_string(),
                    left_type: CanonicalType::Text,
                    right_type: CanonicalType::Text,
                },
            ],
            key: vec![KeyColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
                nullable: false,
            }],
            excluded_left: Vec::new(),
            excluded_right: Vec::new(),
            mode: DiffMode::Merge,
            options: DataDiffOptions::default(),
        }
    }

    fn stream(id: i128, name: &str) -> StreamRow {
        let values = vec![CanonicalValue::Int(id), CanonicalValue::Text(name.into())];
        StreamRow {
            pk: vec![CanonicalValue::Int(id)].into_boxed_slice(),
            row_hash: [0; 32],
            values: values.into_boxed_slice(),
        }
    }

    fn sample_rows() -> Vec<RowDiff> {
        vec![
            RowDiff::LeftOnly(stream(1, "nuevo")),
            RowDiff::RightOnly(stream(2, "borrar")),
            RowDiff::Modified {
                pk: vec![CanonicalValue::Int(3)].into_boxed_slice(),
                left: stream(3, "después"),
                right: stream(3, "antes"),
                diff_cols: vec![1],
            },
        ]
    }

    #[test]
    fn filtra_por_estado() {
        let mut grid = DataGridState::default();
        grid.clear(Some(plan()));
        grid.push_rows(sample_rows());
        assert_eq!(grid.total(), 3);
        assert_eq!(grid.visible_len(), 3);
        assert_eq!(grid.counts(), (1, 1, 1));

        grid.set_filter(DiffFilter::Modified);
        assert_eq!(grid.visible_len(), 1);
        assert_eq!(grid.real_index(0), Some(2));

        grid.set_filter(DiffFilter::LeftOnly);
        assert_eq!(grid.visible_len(), 1);
        assert_eq!(grid.real_index(0), Some(0));

        grid.set_filter(DiffFilter::All);
        assert_eq!(grid.visible_len(), 3);
    }

    #[test]
    fn lotes_nuevos_respetan_el_filtro_activo() {
        let mut grid = DataGridState::default();
        grid.clear(Some(plan()));
        grid.set_filter(DiffFilter::RightOnly);
        grid.push_rows(sample_rows());
        assert_eq!(grid.total(), 3);
        assert_eq!(grid.visible_len(), 1);
        assert_eq!(grid.real_index(0), Some(1));
    }

    #[test]
    fn formatea_valores_especiales() {
        assert_eq!(
            format_value(&CanonicalValue::Null, &CanonicalType::Text),
            "NULL"
        );
        assert_eq!(
            format_value(&CanonicalValue::Bool(true), &CanonicalType::Boolean),
            "true"
        );
        assert_eq!(
            format_value(
                &CanonicalValue::TimestampMicros(0),
                &CanonicalType::TimestampUtc
            ),
            "1970-01-01 00:00:00.000000"
        );
        assert_eq!(
            format_value(
                &CanonicalValue::TimestampMicros(-((3600 + 2 * 60 + 3) * 1_000_000)),
                &CanonicalType::Time
            ),
            "-01:02:03.000000"
        );
        assert_eq!(
            format_value(
                &CanonicalValue::LargeBlob {
                    byte_len: 70_000,
                    hash: [0; 32]
                },
                &CanonicalType::Blob
            ),
            "<BLOB 70000 bytes>"
        );
        assert_eq!(
            format_value(&CanonicalValue::Text("a\nb".into()), &CanonicalType::Text),
            "a\\nb"
        );
    }

    #[test]
    fn grilla_virtualiza_muchas_filas() {
        let mut grid = DataGridState::default();
        grid.clear(Some(plan()));
        let rows = (0..10_000)
            .map(|index| RowDiff::LeftOnly(stream(index as i128, "fila")))
            .collect();
        grid.push_rows(rows);
        assert_eq!(grid.visible_len(), 10_000);
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = grid.show(ui);
            });
        });
    }

    #[test]
    fn grilla_se_dibuja_sin_panico() {
        let mut grid = DataGridState::default();
        grid.clear(Some(plan()));
        grid.push_rows(sample_rows());
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = grid.show(ui);
            });
        });
    }
}
