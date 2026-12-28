//! Pestaña de datos: planificación y ejecución del data diff.

use std::sync::Arc;

use eframe::egui::{self, RichText, Ui};
use sqlx::Connection;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::diff::{
    build_plan, data_diff_channel, run_data_diff, BlobMode, CustomQueries, DataDiffOptions,
    DataDiffPlan, DiffStats, DiffStore, FilterCondition, FilterOperator, KeylessMode,
    SyncDirection,
};
use crate::db::model::TableKind;
use crate::db::profile::DbProfile;
use crate::db::report::{ReportContext, ReportFormat, ReportTable};
use crate::db::{DataSide, DbError};

use super::conn_modal::Side;
use super::state::{FilterForm, TableRule, UiMsg};
use super::DbUiState;

impl DbUiState {
    pub(super) fn cancel_data(&mut self) {
        if self.data_task.take().is_some() {
            if let Some(cancel) = self.cancel.take() {
                cancel.cancel();
            }
            self.running = false;
            self.grid.release_store();
        }
    }

    // ─────────────────────────── Datos ───────────────────────────

    pub(super) fn data_tab(&mut self, ui: &mut Ui) {
        if self.left.meta.is_none() || self.right.meta.is_none() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(crate::i18n::tr("Compara primero los esquemas para poder comparar los datos."));
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(crate::i18n::tr("Dirección")).size(11.0));
            egui::ComboBox::from_id_salt("db-sync-direction")
                .selected_text(self.direction.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.direction,
                        SyncDirection::LeftToRight,
                        SyncDirection::LeftToRight.label(),
                    );
                    ui.selectable_value(
                        &mut self.direction,
                        SyncDirection::RightToLeft,
                        SyncDirection::RightToLeft.label(),
                    );
                });
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.manual_key)
                    .desired_width(190.0)
                    .hint_text(crate::i18n::tr("Clave manual (col1, col2)")),
            )
            .on_hover_text(
                crate::i18n::tr("Solo se usa si la tabla no tiene PRIMARY KEY ni una clave UNIQUE NOT NULL."),
            );
            ui.separator();
            ui.label(RichText::new(crate::i18n::tr("Sin clave")).size(11.0));
            egui::ComboBox::from_id_salt("db-keyless-mode")
                .selected_text(self.keyless_mode.label())
                .show_ui(ui, |ui| {
                    for mode in [KeylessMode::Exact, KeylessMode::Checksum] {
                        ui.selectable_value(&mut self.keyless_mode, mode, mode.label())
                            .on_hover_text(match mode {
                                KeylessMode::Exact =>
                                    crate::i18n::tr("Compara el multiconjunto completo usando disco; trata duplicados con exactitud."),
                                KeylessMode::Checksum =>
                                    crate::i18n::tr("Solo compara un resumen probabilístico en memoria constante; no demuestra igualdad."),
                            });
                    }
                });
            ui.separator();
            ui.label(RichText::new("BLOB").size(11.0));
            egui::ComboBox::from_id_salt("db-blob-mode")
                .selected_text(self.blob_mode.label())
                .show_ui(ui, |ui| {
                    for mode in [
                        BlobMode::Hash,
                        BlobMode::Size,
                        BlobMode::Full,
                        BlobMode::Exclude,
                    ] {
                        ui.selectable_value(&mut self.blob_mode, mode, mode.label())
                            .on_hover_text(mode.description());
                    }
                });
            if ui
                .add_enabled(
                    !self.running && self.selected_is_table(),
                    egui::Button::new(crate::i18n::tr("Comparar datos")),
                )
                .clicked()
            {
                self.start_data_diff(ui.ctx());
            }
            if self.running && ui.button(crate::i18n::tr("Cancelar")).clicked() {
                self.cancel_all();
            }
        });
        self.filters_panel(ui);
        if !self.recent_results.is_empty() {
            egui::CollapsingHeader::new(crate::trf!("Resultados recientes ({})", _0 = self.recent_results.len().min(5)))
            .default_open(false)
            .show(ui, |ui| {
                for recent in self.recent_results.iter().take(5) {
                    ui.label(
                        RichText::new(format!("{} · {} · {} · +{} -{} ~{}", recent.at, recent.table, recent.mode, recent.left_only, recent.right_only, recent.modified))
                        .size(10.5)
                        .weak(),
                    );
                }
            });
        }
        if let Some(table) = &self.selected_table {
            ui.label(
                RichText::new(crate::trf!("Objeto seleccionado: {table}", table = table))
                    .weak()
                    .size(11.0),
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(crate::trf!("IZQ: {}", _0 = self.side_connection_label(Side::Left)))
                    .weak()
                    .size(10.5),
            );
            ui.separator();
            ui.label(
                RichText::new(crate::trf!("DER: {}", _0 = self.side_connection_label(Side::Right)))
                    .weak()
                    .size(10.5),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(crate::i18n::tr("Informe")).size(11.0));
            egui::ComboBox::from_id_salt("db-report-format")
                .selected_text(self.report_format.label())
                .show_ui(ui, |ui| {
                    for format in [ReportFormat::Html, ReportFormat::Csv, ReportFormat::Json] {
                        ui.selectable_value(&mut self.report_format, format, format.label());
                    }
                });
        });
        ui.separator();
        let action = self.grid.show(ui, self.runtime.as_ref());
        if action.generate_script {
            self.generate_script(ui.ctx(), true);
        }
        if action.export_report {
            self.export_report(ui.ctx());
        }
    }

    fn export_report(&mut self, ctx: &egui::Context) {
        let (Some(plan), Some(store)) = (self.grid.plan.clone(), self.grid.store().cloned()) else {
            self.error = Some(crate::i18n::tr("Compara los datos antes de exportar un informe.").to_string());
            return;
        };
        if !self.grid.finished {
            self.error = Some(crate::i18n::tr("Espera a que termine la comparación.").to_string());
            return;
        }
        let (Some(left_meta), Some(right_meta)) =
            (self.left.meta.as_ref(), self.right.meta.as_ref())
        else {
            self.error = Some(crate::i18n::tr("Faltan los esquemas comparados.").to_string());
            return;
        };
        let Some(table) = self.selected_table.clone() else {
            self.error = Some(crate::i18n::tr("Selecciona una tabla.").to_string());
            return;
        };
        let mut warnings = Vec::new();
        if !plan.excluded_blobs.is_empty() {
            warnings.push(crate::trf!("BLOB excluidos del diff: {}", _0 = plan.excluded_blobs.join(", ")));
        }
        if !plan.excluded_columns.is_empty() {
            warnings.push(crate::trf!("Columnas excluidas: {}", _0 = plan.excluded_columns.join(", ")));
        }
        if plan.options.custom_queries.left.is_some() || plan.options.custom_queries.right.is_some()
        {
            warnings.push(crate::i18n::tr("La comparación usó consultas SELECT personalizadas.").to_string());
        }
        if !self.filter_left.column.trim().is_empty() || !self.filter_right.column.trim().is_empty()
        {
            warnings.push(crate::trf!("Filtros aplicados: IZQ [{}], DER [{}]", _0 = Self::filter_condition(&self.filter_left)
                    .map(|filter| format!("{} {}", filter.column, filter.operator.label()))
                    .unwrap_or_default(), _1 = Self::filter_condition(&self.filter_right)
                    .map(|filter| format!("{} {}", filter.column, filter.operator.label()))
                    .unwrap_or_default()));
        }
        let context = ReportContext {
            generated_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            left: self.side_connection_label(Side::Left),
            right: self.side_connection_label(Side::Right),
            direction: self.direction.label().to_string(),
            left_schema: left_meta.schema.clone(),
            right_schema: right_meta.schema.clone(),
            table: table.clone(),
            tables: self
                .left
                .tables
                .iter()
                .map(|row| ReportTable {
                    name: row.name.clone(),
                    status: row.status.label().to_string(),
                    columns: row.columns,
                })
                .collect(),
            stats: self.grid.stats,
            checksum: self.grid.checksum,
            warnings,
            blob_mode: self.blob_mode.label().to_string(),
            keyless_mode: self.keyless_mode.label().to_string(),
            trim_trailing_spaces: self.trim_trailing_spaces,
            excluded_columns: plan.excluded_columns.clone(),
        };
        let format = self.report_format;
        let Some(path) = rfd::FileDialog::new()
            .add_filter(format.label(), &[format.extension()])
            .set_file_name(format!("informe-{table}.{}", format.extension(), table = table))
            .save_file()
        else {
            return;
        };
        let Some(runtime) = self.ensure_runtime() else {
            return;
        };
        let handle = runtime.handle().clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.status = crate::i18n::tr("Generando informe…").to_string();
        std::thread::spawn(move || {
            let result =
                crate::db::report::write_report(format, &path, &context, &plan, &store, &handle)
                    .map(|outcome| crate::trf!("{} ({} diferencias)", _0 = path.display(), _1 = outcome.rows))
                    .map_err(|error| crate::trf!("No se pudo escribir el informe: {error}", error = error));
            let _ = tx.send(UiMsg::ReportSaved(result));
            ctx.request_repaint();
        });
    }

    /// Reglas actuales asociadas a la tabla seleccionada.
    pub(super) fn current_table_rule(&self) -> Option<(String, TableRule)> {
        let name = self.selected_table.clone()?;
        Some((
            name,
            TableRule {
                manual_key: self.manual_key.clone(),
                blob_mode: self.blob_mode,
                keyless_mode: self.keyless_mode,
                trim_trailing_spaces: self.trim_trailing_spaces,
                excluded_columns: self.excluded_columns.clone(),
                filter_left: self.filter_left.clone(),
                filter_right: self.filter_right.clone(),
                custom_queries_enabled: self.custom_queries_enabled,
                left_query: self.left_query.clone(),
                right_query: self.right_query.clone(),
            },
        ))
    }

    /// Guarda las reglas de la tabla actual antes de cambiar de tabla.
    pub(super) fn save_current_table_rule(&mut self) {
        if let Some((name, rule)) = self.current_table_rule() {
            self.table_rules.insert(name, rule);
        }
    }

    /// Carga las reglas de una tabla (o valores por defecto).
    pub(super) fn load_table_rule(&mut self, table: Option<&str>) {
        let rule = table
            .and_then(|name| self.table_rules.get(name).cloned())
            .unwrap_or_default();
        self.manual_key = rule.manual_key;
        self.blob_mode = rule.blob_mode;
        self.keyless_mode = rule.keyless_mode;
        self.trim_trailing_spaces = rule.trim_trailing_spaces;
        self.excluded_columns = rule.excluded_columns;
        self.filter_left = rule.filter_left;
        self.filter_right = rule.filter_right;
        self.custom_queries_enabled = rule.custom_queries_enabled;
        self.left_query = rule.left_query;
        self.right_query = rule.right_query;
    }

    fn filters_panel(&mut self, ui: &mut Ui) {
        let columns = self.common_columns();
        egui::CollapsingHeader::new(crate::i18n::tr("Filtros, columnas y consultas"))
            .default_open(false)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(
                        &mut self.trim_trailing_spaces,
                        crate::i18n::tr("Ignorar espacios finales en texto"),
                    );
                    ui.separator();
                    ui.checkbox(
                        &mut self.custom_queries_enabled,
                        crate::i18n::tr("Comparar consultas SELECT independientes"),
                    );
                });
                if self.custom_queries_enabled {
                    let hint = crate::i18n::tr("SELECT ... (solo lectura; debe devolver las columnas y la clave)");
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("Las consultas se ejecutan en conexiones de solo lectura. No uses parámetros posicionales."),
                        )
                        .weak()
                        .size(10.5),
                    );
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(crate::i18n::tr("Consulta IZQ")).strong().size(10.5));
                            ui.add(
                                egui::TextEdit::multiline(&mut self.left_query)
                                    .code_editor()
                                    .desired_rows(3)
                                    .desired_width(360.0)
                                    .hint_text(hint),
                            );
                        });
                        ui.vertical(|ui| {
                            ui.label(RichText::new(crate::i18n::tr("Consulta DER")).strong().size(10.5));
                            ui.add(
                                egui::TextEdit::multiline(&mut self.right_query)
                                    .code_editor()
                                    .desired_rows(3)
                                    .desired_width(360.0)
                                    .hint_text(hint),
                            );
                        });
                    });
                }
                if !columns.is_empty() {
                    ui.label(RichText::new(crate::i18n::tr("Columnas comparadas")).size(10.5));
                    egui::ScrollArea::vertical()
                        .id_salt("db-column-selection")
                        .max_height(96.0)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for column in &columns {
                                    let mut included =
                                        !self.excluded_columns.contains(column.as_str());
                                    if ui.checkbox(&mut included, column).changed() {
                                        if included {
                                            self.excluded_columns.remove(column);
                                        } else {
                                            self.excluded_columns.insert(column.clone());
                                        }
                                    }
                                }
                            });
                        });
                }
                ui.separator();
                self.filter_row(ui, crate::i18n::tr("Filtro IZQ"), true);
                self.filter_row(ui, crate::i18n::tr("Filtro DER"), false);
            });
    }

    fn filter_row(&mut self, ui: &mut Ui, label: &str, left: bool) {
        let form = if left {
            &mut self.filter_left
        } else {
            &mut self.filter_right
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(label).size(10.5));
            ui.add(
                egui::TextEdit::singleline(&mut form.column)
                    .desired_width(130.0)
                    .hint_text(crate::i18n::tr("columna")),
            );
            egui::ComboBox::from_id_salt(if left {
                "db-filter-op-left"
            } else {
                "db-filter-op-right"
            })
            .selected_text(form.operator.label())
            .show_ui(ui, |ui| {
                for operator in [
                    FilterOperator::Eq,
                    FilterOperator::NotEq,
                    FilterOperator::Less,
                    FilterOperator::LessEq,
                    FilterOperator::Greater,
                    FilterOperator::GreaterEq,
                    FilterOperator::Like,
                    FilterOperator::IsNull,
                    FilterOperator::IsNotNull,
                ] {
                    ui.selectable_value(&mut form.operator, operator, operator.label());
                }
            });
            if !matches!(
                form.operator,
                FilterOperator::IsNull | FilterOperator::IsNotNull
            ) {
                ui.add(
                    egui::TextEdit::singleline(&mut form.value)
                        .desired_width(150.0)
                        .hint_text(crate::i18n::tr("valor")),
                );
            }
        });
    }

    fn common_columns(&self) -> Vec<String> {
        let Some(table) = self.selected_table.as_deref() else {
            return Vec::new();
        };
        let (Some(left), Some(right)) = (self.left.meta.as_ref(), self.right.meta.as_ref()) else {
            return Vec::new();
        };
        let Some(left_table) = left.tables.get(table) else {
            return Vec::new();
        };
        let Some(right_table) = right.tables.get(table) else {
            return Vec::new();
        };
        let mut columns = left_table
            .columns
            .iter()
            .filter(|column| {
                right_table
                    .columns
                    .iter()
                    .any(|right| right.name == column.name)
            })
            .map(|column| column.name.clone())
            .collect::<Vec<_>>();
        columns.sort();
        columns
    }

    fn filter_condition(form: &FilterForm) -> Option<FilterCondition> {
        let column = form.column.trim();
        if column.is_empty() {
            return None;
        }
        Some(FilterCondition {
            column: column.to_string(),
            operator: form.operator,
            value: if matches!(
                form.operator,
                FilterOperator::IsNull | FilterOperator::IsNotNull
            ) {
                None
            } else {
                Some(form.value.clone())
            },
        })
    }

    fn selected_is_table(&self) -> bool {
        let Some(name) = self.selected_table.as_deref() else {
            return false;
        };
        let left = self
            .left
            .meta
            .as_ref()
            .and_then(|meta| meta.tables.get(name));
        let right = self
            .right
            .meta
            .as_ref()
            .and_then(|meta| meta.tables.get(name));
        matches!(
            (left, right),
            (Some(left), Some(right))
                if left.kind == TableKind::Table && right.kind == TableKind::Table
        )
    }

    fn build_data_plan(&self, table: &str) -> Result<DataDiffPlan, String> {
        let left_meta = self
            .left
            .meta
            .as_ref()
            .ok_or_else(|| crate::i18n::tr("Falta el esquema izquierdo.").to_string())?;
        let right_meta = self
            .right
            .meta
            .as_ref()
            .ok_or_else(|| crate::i18n::tr("Falta el esquema derecho.").to_string())?;
        let left_table = left_meta
            .tables
            .get(table)
            .ok_or_else(|| crate::trf!("La tabla '{table}' no existe a la izquierda.", table = table))?;
        let right_table = right_meta
            .tables
            .get(table)
            .ok_or_else(|| crate::trf!("La tabla '{table}' no existe a la derecha.", table = table))?;
        if left_table.kind != TableKind::Table || right_table.kind != TableKind::Table {
            return Err(crate::i18n::tr("El data diff solo compara tablas, no vistas.").to_string());
        }
        let mut options = DataDiffOptions {
            blob_mode: self.blob_mode,
            keyless_mode: self.keyless_mode,
            trim_trailing_spaces: self.trim_trailing_spaces,
            excluded_columns: self.excluded_columns.iter().cloned().collect(),
            left_filters: Self::filter_condition(&self.filter_left)
                .into_iter()
                .collect(),
            right_filters: Self::filter_condition(&self.filter_right)
                .into_iter()
                .collect(),
            custom_queries: CustomQueries {
                left: self
                    .custom_queries_enabled
                    .then(|| self.left_query.trim().to_string())
                    .filter(|query| !query.is_empty()),
                right: self
                    .custom_queries_enabled
                    .then(|| self.right_query.trim().to_string())
                    .filter(|query| !query.is_empty()),
            },
            ..DataDiffOptions::default()
        };
        let key = self
            .manual_key
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !key.is_empty() {
            options.key_columns = Some(key);
        }
        build_plan(
            &left_meta.schema,
            left_table,
            &right_meta.schema,
            right_table,
            options,
        )
        .map_err(|error| error.to_string())
    }

    pub(super) fn start_data_diff(&mut self, ctx: &egui::Context) {
        let Some(table) = self.selected_table.clone() else {
            self.error = Some(crate::i18n::tr("Selecciona una tabla en la pestaña «Esquema».").to_string());
            return;
        };
        let plan = match self.build_data_plan(&table) {
            Ok(plan) => plan,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let left_profile = match self.left.form.to_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.left.error = Some(error);
                return;
            }
        };
        let right_profile = match self.right.form.to_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.right.error = Some(error);
                return;
            }
        };
        let left_side = self
            .left
            .introspector
            .as_ref()
            .and_then(|introspector| introspector.data_side().ok());
        let right_side = self
            .right
            .introspector
            .as_ref()
            .and_then(|introspector| introspector.data_side().ok());
        self.cancel_all();
        let store = match DiffStore::create() {
            Ok(store) => Arc::new(store),
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        self.grid.clear(Some(plan.clone()));
        self.grid.attach_store(store.clone());
        self.running = true;
        self.error = None;
        self.status = crate::trf!("Comparando datos de '{table}'…", table = table);
        let cancel = CancellationToken::new();
        let task = self.next_task();
        self.data_task = Some(task);
        if let Some(previous) = self.cancel.replace(cancel.clone()) {
            previous.cancel();
        }
        let done_tx = self.tx.clone();
        let progress_tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            self.data_task = None;
            return;
        };
        runtime.spawn(async move {
            let result = run_data_task(
                left_profile,
                right_profile,
                left_side,
                right_side,
                plan,
                cancel,
                store,
                task,
                progress_tx,
            )
            .await
            .map_err(|error| error.to_string());
            let _ = done_tx.send(UiMsg::DataFinished { task, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn next_task(&mut self) -> u64 {
        self.task_seq = self.task_seq.wrapping_add(1);
        self.task_seq
    }

    pub(super) fn ensure_runtime(&mut self) -> Option<&Runtime> {
        if self.runtime.is_none() {
            let built = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("db-ui")
                .enable_all()
                .build();
            match built {
                Ok(runtime) => self.runtime = Some(runtime),
                Err(error) => {
                    self.error = Some(crate::trf!("No se pudo iniciar el runtime asíncrono: {error}", error = error));
                    return None;
                }
            }
        }
        self.runtime.as_ref()
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_data_task(
    left: DbProfile,
    right: DbProfile,
    left_side: Option<DataSide>,
    right_side: Option<DataSide>,
    plan: DataDiffPlan,
    cancel: CancellationToken,
    store: Arc<DiffStore>,
    task: u64,
    ui_tx: std::sync::mpsc::Sender<UiMsg>,
) -> Result<DiffStats, DbError> {
    let (left_side, right_side, left_pool, right_pool) = match (left_side, right_side) {
        (Some(left_side), Some(right_side)) => (left_side, right_side, None, None),
        _ => {
            let (left_pool, right_pool) = tokio::try_join!(
                DbPool::connect(&left, &cancel),
                DbPool::connect(&right, &cancel)
            )?;
            let left_side = DataSide::from_pool(&left_pool)?;
            let right_side = DataSide::from_pool(&right_pool)?;
            (left_side, right_side, Some(left_pool), Some(right_pool))
        }
    };

    // El esquema del almacén se crea aquí, no en el hilo de la interfaz.
    store.init().await?;
    let mut conn = store.open().await?;
    let (diff_tx, mut diff_rx) = data_diff_channel(&plan.options);
    let runner_plan = plan.clone();
    let runner_cancel = cancel.clone();
    let runner = tokio::spawn(async move {
        run_data_diff(left_side, right_side, runner_plan, &runner_cancel, diff_tx).await
    });

    let mut left_only = 0u64;
    let mut right_only = 0u64;
    let mut modified = 0u64;
    let mut batches = 0usize;
    while let Some(event) = diff_rx.recv().await {
        match event {
            crate::db::diff::DataDiffEvent::Chunk(rows) => {
                for diff in &rows {
                    match diff {
                        crate::db::diff::RowDiff::LeftOnly(_) => left_only += 1,
                        crate::db::diff::RowDiff::RightOnly(_) => right_only += 1,
                        crate::db::diff::RowDiff::Modified { .. } => modified += 1,
                    }
                }
                if let Err(error) = store.insert_batch(&mut conn, &rows).await {
                    runner.abort();
                    return Err(error);
                }
                batches += 1;
                // Se notifica cada pocos lotes: suficiente para que los
                // contadores avancen sin saturar el canal de la interfaz.
                if batches.is_multiple_of(8)
                    && ui_tx
                        .send(UiMsg::DataProgress {
                            task,
                            left_only,
                            right_only,
                            modified,
                        })
                        .is_err()
                {
                    runner.abort();
                    return Err(DbError::Cancelled);
                }
            }
            crate::db::diff::DataDiffEvent::Checksum(stats) => {
                let _ = ui_tx.send(UiMsg::DataChecksum { task, stats });
            }
            crate::db::diff::DataDiffEvent::Finished(_) => {}
        }
    }

    let stats = match runner.await {
        Ok(result) => result?,
        Err(error) => {
            return Err(DbError::DataDiff(crate::trf!("la tarea de comparación falló: {error}", error = error)))
        }
    };
    let _ = ui_tx.send(UiMsg::DataProgress {
        task,
        left_only,
        right_only,
        modified,
    });
    let _ = conn.close().await;
    // Mantiene vivos el pool y el túnel SSH hasta que ambos streams terminan.
    drop(left_pool);
    drop(right_pool);
    Ok(stats)
}
