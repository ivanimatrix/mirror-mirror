//! Pestaña de datos: planificación y ejecución del data diff.

use eframe::egui::{self, RichText, Ui};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::diff::{
    build_plan, data_diff_channel, run_data_diff, DataDiffEvent, DataDiffOptions, DataDiffPlan,
    DiffStats, SyncDirection,
};
use crate::db::model::TableKind;
use crate::db::profile::DbProfile;
use crate::db::{DataSide, DbError};

use super::conn_modal::Side;
use super::state::UiMsg;
use super::DbUiState;

impl DbUiState {
    pub(super) fn cancel_data(&mut self) {
        if self.data_task.take().is_some() {
            if let Some(cancel) = self.cancel.take() {
                cancel.cancel();
            }
            self.data_rx = None;
            self.running = false;
        }
    }

    // ─────────────────────────── Datos ───────────────────────────

    pub(super) fn data_tab(&mut self, ui: &mut Ui) {
        if self.left.meta.is_none() || self.right.meta.is_none() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label("Compara primero los esquemas para poder comparar los datos.");
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Dirección").size(11.0));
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
                    .hint_text("Clave manual (col1, col2)"),
            )
            .on_hover_text(
                "Solo se usa si la tabla no tiene PRIMARY KEY ni una clave UNIQUE NOT NULL.",
            );
            if ui
                .add_enabled(
                    !self.running && self.selected_is_table(),
                    egui::Button::new("Comparar datos"),
                )
                .clicked()
            {
                self.start_data_diff(ui.ctx());
            }
            if self.running && ui.button("Cancelar").clicked() {
                self.cancel_all();
            }
        });
        if let Some(table) = &self.selected_table {
            ui.label(
                RichText::new(format!("Objeto seleccionado: {table}"))
                    .weak()
                    .size(11.0),
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("IZQ: {}", self.side_connection_label(Side::Left)))
                    .weak()
                    .size(10.5),
            );
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "DER: {}",
                    self.side_connection_label(Side::Right)
                ))
                .weak()
                .size(10.5),
            );
        });
        ui.separator();
        let action = self.grid.show(ui);
        if action.generate_script {
            self.generate_script(true);
        }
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
            .ok_or_else(|| "Falta el esquema izquierdo.".to_string())?;
        let right_meta = self
            .right
            .meta
            .as_ref()
            .ok_or_else(|| "Falta el esquema derecho.".to_string())?;
        let left_table = left_meta
            .tables
            .get(table)
            .ok_or_else(|| format!("La tabla '{table}' no existe a la izquierda."))?;
        let right_table = right_meta
            .tables
            .get(table)
            .ok_or_else(|| format!("La tabla '{table}' no existe a la derecha."))?;
        if left_table.kind != TableKind::Table || right_table.kind != TableKind::Table {
            return Err("El data diff solo compara tablas, no vistas.".to_string());
        }
        let mut options = DataDiffOptions::default();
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
            self.error = Some("Selecciona una tabla en la pestaña «Esquema».".to_string());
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
        let (tx, rx) = data_diff_channel(&plan.options);
        self.data_rx = Some(rx);
        self.grid.clear(Some(plan.clone()));
        self.running = true;
        self.error = None;
        self.status = format!("Comparando datos de '{table}'…");
        let cancel = CancellationToken::new();
        let task = self.next_task();
        self.data_task = Some(task);
        if let Some(previous) = self.cancel.replace(cancel.clone()) {
            previous.cancel();
        }
        let done_tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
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
                tx,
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
                    self.error = Some(format!("No se pudo iniciar el runtime asíncrono: {error}"));
                    return None;
                }
            }
        }
        self.runtime.as_ref()
    }
}

async fn run_data_task(
    left: DbProfile,
    right: DbProfile,
    left_side: Option<DataSide>,
    right_side: Option<DataSide>,
    plan: DataDiffPlan,
    cancel: CancellationToken,
    tx: tokio::sync::mpsc::Sender<DataDiffEvent>,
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
    let stats = run_data_diff(left_side, right_side, plan, &cancel, tx).await?;
    // Mantiene vivos el pool y el túnel SSH hasta que ambos streams terminan.
    drop(left_pool);
    drop(right_pool);
    Ok(stats)
}
