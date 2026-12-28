//! Grilla virtualizada de diferencias de filas.
//!
//! Usa `egui_extras::TableBuilder` con altura de fila fija: solo se construyen
//! las celdas de las filas visibles. Los filtros operan sobre índices ya
//! calculados, no sobre una copia de las filas.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use eframe::egui::{self, Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use tokio::runtime::Runtime;

use crate::db::diff::{
    BlobMode, ChecksumStats, DataDiffPlan, DiffStats, DiffStore, RowDiff, StoreFilter,
};
use crate::db::model::{CanonicalType, CanonicalValue};

/// Filas que se cargan por página desde el almacén temporal.
const PAGE_SIZE: usize = 256;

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
            DiffFilter::All => crate::i18n::tr("Todas"),
            DiffFilter::LeftOnly => crate::i18n::tr("Solo izquierda"),
            DiffFilter::RightOnly => crate::i18n::tr("Solo derecha"),
            DiffFilter::Modified => crate::i18n::tr("Modificadas"),
        }
    }
}

/// Acciones que la grilla pide al orquestador.
#[derive(Debug, Clone, Copy, Default)]
pub struct DataGridAction {
    pub generate_script: bool,
    pub export_report: bool,
}

/// Página cargada desde el almacén temporal.
struct PageCache {
    filter: DiffFilter,
    offset: usize,
    rows: Vec<RowDiff>,
}

impl PageCache {
    fn covers(&self, filter: DiffFilter, index: usize) -> bool {
        self.filter == filter && index >= self.offset && index < self.offset + self.rows.len()
    }
}

impl From<DiffFilter> for StoreFilter {
    fn from(filter: DiffFilter) -> Self {
        match filter {
            DiffFilter::All => StoreFilter::All,
            DiffFilter::LeftOnly => StoreFilter::LeftOnly,
            DiffFilter::RightOnly => StoreFilter::RightOnly,
            DiffFilter::Modified => StoreFilter::Modified,
        }
    }
}

/// Estado de la grilla de datos.
///
/// Las diferencias ya no se acumulan en RAM: se guardan en un [`DiffStore`]
/// temporal y solo se consulta la página visible.
pub struct DataGridState {
    pub plan: Option<DataDiffPlan>,
    pub filter: DiffFilter,
    store: Option<Arc<DiffStore>>,
    page: Option<PageCache>,
    pub store_error: Option<String>,
    pub stats: DiffStats,
    pub checksum: Option<ChecksumStats>,
    pub finished: bool,
}

impl Default for DataGridState {
    fn default() -> Self {
        Self {
            plan: None,
            filter: DiffFilter::All,
            store: None,
            page: None,
            store_error: None,
            stats: DiffStats::default(),
            checksum: None,
            finished: false,
        }
    }
}

impl DataGridState {
    /// Reinicia la grilla para una nueva comparación y libera el almacén anterior.
    pub fn clear(&mut self, plan: Option<DataDiffPlan>) {
        self.plan = plan;
        self.filter = DiffFilter::All;
        self.store = None;
        self.page = None;
        self.store_error = None;
        self.stats = DiffStats::default();
        self.checksum = None;
        self.finished = false;
    }

    /// Asocia el almacén temporal que recibirá las diferencias.
    pub fn attach_store(&mut self, store: Arc<DiffStore>) {
        self.store = Some(store);
        self.page = None;
    }

    /// Acceso al almacén temporal (lo usa la generación de SQL).
    pub fn store(&self) -> Option<&Arc<DiffStore>> {
        self.store.as_ref()
    }

    /// Libera el almacén y los resultados conservando el plan seleccionado.
    pub fn release_store(&mut self) {
        self.store = None;
        self.page = None;
        self.store_error = None;
        self.stats = DiffStats::default();
        self.checksum = None;
        self.finished = false;
    }

    /// Actualiza los contadores mientras la comparación sigue en curso.
    pub fn update_progress(&mut self, left_only: u64, right_only: u64, modified: u64) {
        self.stats.left_only = left_only;
        self.stats.right_only = right_only;
        self.stats.modified = modified;
    }

    pub fn finish(&mut self, stats: DiffStats) {
        self.stats = stats;
        self.finished = true;
        self.page = None;
    }

    /// Cambia el filtro; la página se recarga desde el almacén.
    pub fn set_filter(&mut self, filter: DiffFilter) {
        if filter == self.filter {
            return;
        }
        self.filter = filter;
        self.page = None;
    }

    pub fn total(&self) -> usize {
        let total = self
            .stats
            .left_only
            .saturating_add(self.stats.right_only)
            .saturating_add(self.stats.modified);
        usize::try_from(total).unwrap_or(usize::MAX)
    }

    pub fn visible_len(&self) -> usize {
        let count = match self.filter {
            DiffFilter::All => self
                .stats
                .left_only
                .saturating_add(self.stats.right_only)
                .saturating_add(self.stats.modified),
            DiffFilter::LeftOnly => self.stats.left_only,
            DiffFilter::RightOnly => self.stats.right_only,
            DiffFilter::Modified => self.stats.modified,
        };
        usize::try_from(count).unwrap_or(usize::MAX)
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        (
            usize::try_from(self.stats.left_only).unwrap_or(usize::MAX),
            usize::try_from(self.stats.right_only).unwrap_or(usize::MAX),
            usize::try_from(self.stats.modified).unwrap_or(usize::MAX),
        )
    }

    pub fn show(&mut self, ui: &mut Ui, runtime: Option<&Runtime>) -> DataGridAction {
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
                    ui.label(crate::i18n::tr("Elige una tabla en la pestaña «Esquema» para comparar sus datos."));
                });
                return action;
            }
        };

        let palette = grid_palette(ui);
        ui.horizontal_wrapped(|ui| {
            let mut filter = self.filter;
            for (value, label, count) in [
                (DiffFilter::All, crate::i18n::tr("Todas"), self.total()),
                (
                    DiffFilter::LeftOnly,
                    crate::i18n::tr("Solo izq."),
                    usize::try_from(self.stats.left_only).unwrap_or(usize::MAX),
                ),
                (
                    DiffFilter::RightOnly,
                    crate::i18n::tr("Solo der."),
                    usize::try_from(self.stats.right_only).unwrap_or(usize::MAX),
                ),
                (
                    DiffFilter::Modified,
                    crate::i18n::tr("Modificadas"),
                    usize::try_from(self.stats.modified).unwrap_or(usize::MAX),
                ),
            ] {
                if grid_filter_pill(ui, &palette, label, count, filter == value).clicked() {
                    filter = value;
                }
            }
            if filter != self.filter {
                self.set_filter(filter);
            }
            ui.separator();
            let (left_only, right_only, modified) = self.counts();
            ui.label(
                RichText::new(format!("-{left_only}", left_only = left_only))
                    .size(10.5)
                    .color(palette.diff_del_fg),
            );
            ui.label(
                RichText::new(format!("+{right_only}", right_only = right_only))
                    .size(10.5)
                    .color(palette.diff_add_fg),
            );
            ui.label(
                RichText::new(format!("M{modified}", modified = modified))
                    .size(10.5)
                    .color(palette.diff_mod_fg),
            );
            ui.separator();
            if self.finished {
                ui.label(
                    RichText::new(crate::trf!("Iguales: {}", _0 = self.stats.identical_rows))
                    .size(10.5)
                    .color(palette.text_muted),
                );
            } else {
                ui.spinner();
                ui.label(
                    RichText::new(crate::i18n::tr("Comparando…"))
                        .size(10.5)
                        .color(palette.text_muted),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(self.finished, egui::Button::new(crate::i18n::tr("Exportar informe…")))
                    .on_hover_text(crate::i18n::tr("Genera HTML, CSV o JSON desde el almacén temporal, sin cargar todas las filas."))
                    .clicked()
                {
                    action.export_report = true;
                }
                if ui
                    .add_enabled(self.finished, egui::Button::new(crate::i18n::tr("Generar Script SQL ⚡")))
                    .on_hover_text(crate::i18n::tr("Genera DDL + DML en una transacción, sin ejecutarlo."))
                    .clicked()
                {
                    action.generate_script = true;
                }
            });
        });
        if let Some(checksum) = self.checksum {
            ui.label(
                RichText::new(crate::trf!("Checksum (probabilístico): izquierda {} filas | derecha {} filas | {}", _0 = checksum.left_count, _1 = checksum.right_count, _2 = if checksum.equal {
                        crate::i18n::tr("coinciden (no demuestra igualdad)")
                    } else {
                        crate::i18n::tr("distintas")
                    }))
                .weak()
                .size(11.0),
            );
        }
        if self.finished && self.stats.mode == crate::db::diff::DiffMode::Merge {
            ui.label(
                RichText::new(crate::i18n::tr("Modo merge por clave única."))
                    .weak()
                    .size(11.0),
            );
        }
        if self.finished && self.stats.mode == crate::db::diff::DiffMode::Exact {
            ui.label(
                RichText::new(
                    crate::i18n::tr("Modo exacto (multiconjunto): sin clave única; las filas modificadas aparecen como una fila sobrante por lado."),
                )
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
                    RichText::new(crate::trf!("Columnas excluidas | solo izquierda: {left} | solo derecha: {right}", left = left, right = right))
                    .weak()
                    .size(10.5),
                );
            }
            if !plan.excluded_blobs.is_empty() {
                ui.label(
                    RichText::new(crate::trf!("BLOB excluidos del diff y de la sincronización: {}", _0 = plan.excluded_blobs.join(", ")))
                    .size(10.5)
                    .color(amber(ui)),
                );
            }
            if plan.options.blob_mode == BlobMode::Size {
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Modo BLOB «solo tamaño»: dos BLOB del mismo tamaño se consideran iguales aunque su contenido difiera."),
                    )
                    .size(10.5)
                    .color(amber(ui)),
                );
            } else if plan.options.blob_mode == BlobMode::Hash
                && plan.columns.iter().any(|column| {
                    matches!(column.left_type, CanonicalType::Blob)
                        || matches!(column.right_type, CanonicalType::Blob)
                })
            {
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Los BLOB grandes se comparan por longitud + hash; el DML los omite y lo marca con un comentario."),
                    )
                    .size(10.5)
                    .weak(),
                );
            } else if plan.options.blob_mode == BlobMode::Full {
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Modo BLOB «contenido completo»: se leen los BLOB enteros; puede consumir mucha memoria."),
                    )
                    .size(10.5)
                    .color(amber(ui)),
                );
            }
        }
        if let Some(error) = &self.store_error {
            ui.label(
                RichText::new(crate::trf!("No se pudo leer el almacén temporal: {error}", error = error))
                    .size(10.5)
                    .color(ui.visuals().error_fg_color),
            );
        }
        ui.add_space(4.0);

        if self.visible_len() == 0 {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                if self.total() > 0 {
                    ui.label(crate::i18n::tr("Ninguna fila coincide con el filtro."));
                } else if self.checksum.is_some_and(|checksum| !checksum.equal) {
                    ui.label(
                        crate::i18n::tr("El checksum detecta diferencias, pero la tabla no tiene una clave única para detallarlas."),
                    );
                } else {
                    ui.label(crate::i18n::tr("No hay diferencias de datos en esta tabla."));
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
        let visible_len = self.visible_len();
        let filter = self.filter;
        let store = self.store.clone();
        let page = std::cell::RefCell::new(self.page.take());
        let load_error = std::cell::RefCell::new(None::<String>);
        table
            .header(22.0, |mut header| {
                header.col(|ui| {
                    ui.strong(RichText::new(crate::i18n::tr("Status")).size(11.0));
                });
                for column in &columns {
                    header.col(|ui| {
                        let is_key = key_names.iter().any(|name| name == &column.name);
                        if is_key {
                            ui.label(
                                RichText::new("PK")
                                    .monospace()
                                    .size(9.0)
                                    .color(grid_palette(ui).accent),
                            );
                        }
                        ui.strong(RichText::new(&column.name).size(11.0));
                    });
                }
            })
            .body(|body| {
                body.rows(row_height, visible_len, |mut row| {
                    let index = row.index();
                    let mut page_borrow = page.borrow_mut();
                    let needs_page = page_borrow
                        .as_ref()
                        .is_none_or(|cached| !cached.covers(filter, index));
                    if needs_page {
                        if let (Some(store), Some(runtime)) = (store.as_ref(), runtime) {
                            let offset = (index / PAGE_SIZE) * PAGE_SIZE;
                            match runtime.block_on(store.page(filter.into(), offset, PAGE_SIZE)) {
                                Ok(rows) => {
                                    *page_borrow = Some(PageCache {
                                        filter,
                                        offset,
                                        rows,
                                    });
                                }
                                Err(error) => {
                                    *load_error.borrow_mut() = Some(error.to_string());
                                    *page_borrow = Some(PageCache {
                                        filter,
                                        offset,
                                        rows: Vec::new(),
                                    });
                                }
                            }
                        }
                    }
                    let Some(cached) = page_borrow.as_ref() else {
                        return;
                    };
                    let Some(diff) = index
                        .checked_sub(cached.offset)
                        .and_then(|position| cached.rows.get(position))
                    else {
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
        self.page = page.into_inner();
        if let Some(error) = load_error.into_inner() {
            self.store_error = Some(error);
        }
        action
    }
}

fn paint_status(ui: &mut Ui, diff: &RowDiff) {
    let palette = grid_palette(ui);
    let (glyph, label, color, background) = match diff {
        RowDiff::LeftOnly(_) => (
            "-",
            crate::i18n::tr("Solo izquierda"),
            palette.diff_del_fg,
            palette.diff_del_bg,
        ),
        RowDiff::RightOnly(_) => (
            "+",
            crate::i18n::tr("Solo derecha"),
            palette.diff_add_fg,
            palette.diff_add_bg,
        ),
        RowDiff::Modified { .. } => ("M", crate::i18n::tr("Modificada"), palette.diff_mod_fg, palette.diff_mod_bg),
    };
    egui::Frame::none()
        .fill(background)
        .rounding(3.0)
        .inner_margin(egui::Margin::symmetric(5.0, 1.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("{glyph} {label}", glyph = glyph, label = label))
                    .monospace()
                    .size(10.0)
                    .color(color),
            );
        });
}

fn paint_cell(
    ui: &mut Ui,
    diff: &RowDiff,
    column_index: usize,
    column: &crate::db::diff::DiffColumn,
) {
    ui.spacing_mut().item_spacing.x = 3.0;
    let palette = grid_palette(ui);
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
                                .background_color(palette.diff_del_bg)
                                .color(palette.diff_del_fg),
                        );
                    }
                    ui.label(RichText::new("→").size(10.5).color(palette.text_muted));
                    if let Some(value) = right_value {
                        ui.label(
                            RichText::new(format_value(value, &column.right_type))
                                .size(11.0)
                                .background_color(palette.diff_add_bg)
                                .color(palette.diff_add_fg),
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
    let palette = grid_palette(ui);
    let text = format_value(value, data_type);
    let mut rich = RichText::new(text).size(11.0).color(palette.text_primary);
    if matches!(value, CanonicalValue::Null) {
        rich = rich.italics().color(palette.text_muted);
    }
    ui.label(rich);
}

fn grid_palette(ui: &Ui) -> crate::ui::ThemePalette {
    crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
        crate::ui::ThemeMode::Dark
    } else {
        crate::ui::ThemeMode::Light
    })
}

fn grid_filter_pill(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    label: &str,
    count: usize,
    active: bool,
) -> egui::Response {
    let text = format!("{label} · {count}", label = label, count = count);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text, font, Color32::PLACEHOLDER);
    let pad = egui::vec2(9.0, 3.0);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, border, fg) = if active {
            (
                palette.accent.linear_multiply(0.18),
                palette.accent,
                palette.accent,
            )
        } else if resp.hovered() {
            (
                palette.bg_elevated,
                palette.border_strong,
                palette.text_primary,
            )
        } else {
            (
                palette.bg_chrome,
                palette.border_subtle,
                palette.text_secondary,
            )
        };
        ui.painter().rect(
            rect,
            egui::Rounding::same(rect.height() / 2.0),
            fill,
            egui::Stroke::new(1.0_f32, border),
        );
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    resp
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
                format!("{value}", value = value)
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
                    .map(|byte| format!("{:02x}", byte))
                    .collect::<String>();
                if bytes.len() > 24 {
                    crate::trf!("0x{shown}… ({} bytes)", shown = shown, _0 = bytes.len())
                } else {
                    format!("0x{shown}", shown = shown)
                }
            }
        }
        CanonicalValue::LargeBlob { byte_len, .. } => {
            crate::trf!("<BLOB {byte_len} bytes, solo hash>", byte_len = byte_len)
        }
        CanonicalValue::LargeBlobSize { byte_len } => {
            crate::trf!("<BLOB {byte_len} bytes, solo tamaño>", byte_len = byte_len)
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
    format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{fraction:06}", sign = sign, hours = hours, minutes = minutes, seconds = seconds, fraction = fraction)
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
    use sqlx::Connection;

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
            excluded_blobs: Vec::new(),
            excluded_columns: Vec::new(),
            left_filters: Vec::new(),
            right_filters: Vec::new(),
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

    fn seeded_grid() -> DataGridState {
        let mut grid = DataGridState::default();
        grid.clear(Some(plan()));
        let store = Arc::new(DiffStore::create().expect("crear almacén"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            store.init().await.expect("inicializar");
            let mut conn = store.open().await.expect("conectar");
            store
                .insert_batch(&mut conn, &sample_rows())
                .await
                .expect("insertar");
            let _ = conn.close().await;
        });
        grid.attach_store(store);
        grid.update_progress(1, 1, 1);
        grid
    }

    #[test]
    fn filtra_por_estado_contra_el_almacen() {
        let mut grid = seeded_grid();
        assert_eq!(grid.total(), 3);
        assert_eq!(grid.visible_len(), 3);
        assert_eq!(grid.counts(), (1, 1, 1));

        grid.set_filter(DiffFilter::Modified);
        assert_eq!(grid.visible_len(), 1);

        grid.set_filter(DiffFilter::LeftOnly);
        assert_eq!(grid.visible_len(), 1);

        grid.set_filter(DiffFilter::All);
        assert_eq!(grid.visible_len(), 3);
    }

    #[test]
    fn las_paginas_se_leen_del_almacen() {
        let grid = seeded_grid();
        let store = grid.store().expect("almacén");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let rows = runtime
            .block_on(store.page(StoreFilter::Modified, 0, 10))
            .expect("página");
        assert_eq!(rows.len(), 1);
        match &rows[0] {
            RowDiff::Modified { diff_cols, .. } => assert_eq!(diff_cols, &[1]),
            other => panic!("se esperaba modificada: {other:?}"),
        }
        assert!(store.path().exists());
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
            "<BLOB 70000 bytes, solo hash>"
        );
        assert_eq!(
            format_value(&CanonicalValue::Text("a\nb".into()), &CanonicalType::Text),
            "a\\nb"
        );
    }

    #[test]
    fn grilla_se_dibuja_sin_panico() {
        let mut grid = seeded_grid();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = grid.show(ui, Some(&runtime));
            });
        });
    }
}
