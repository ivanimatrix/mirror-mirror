//! Ventanas de aplicación de DDL: confirmación, riesgo, dry run y estado real.

use eframe::egui::{self, RichText};
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::diff::{plan_ddl, DiffMode, RiskCounts, SyncDirection};
use crate::db::model::DbEngine;
use crate::db::profile::DbProfile;
use crate::db::DbError;

use super::conn_modal::Side;
use super::schema::table_meta;
use super::state::{ApplyAction, TableStatus, UiMsg};
use super::DbUiState;

use super::script_view::{copy_file_atomic, generate_script_file};
pub(super) use super::script_view::{ScriptFile, ScriptViewer};

pub(super) struct ApplyPrompt {
    pub(super) table: String,
    pub(super) direction: SyncDirection,
    pub(super) target: DbProfile,
    pub(super) target_label: String,
    pub(super) source_label: String,
    pub(super) script: String,
    pub(super) expected_ddl: String,
    pub(super) warnings: Vec<String>,
    pub(super) risk: RiskCounts,
    pub(super) review: Vec<String>,
    pub(super) requires_destructive: bool,
    pub(super) destructive_confirm: bool,
    pub(super) statements: usize,
    pub(super) confirm: bool,
    pub(super) show_sql: bool,
    pub(super) dry_task: Option<u64>,
    pub(super) dry_result: Option<Result<String, String>>,
}
impl ApplyPrompt {
    fn show(&mut self, ctx: &egui::Context) -> ApplyAction {
        let mut open = true;
        let mut action = ApplyAction::None;
        let palette = crate::ui::palette_for(ctx);
        crate::ui::show_ide_modal(
            ctx,
            &palette,
            "db-apply-modal",
            crate::i18n::tr("Aplicar cambios estructurales"),
            egui::vec2(820.0, 600.0),
            &mut open,
            |ui| {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    crate::i18n::tr("Esta acción modificará la base de datos destino."),
                );
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Puedes cancelar entre sentencias; el estado final se informará según el motor."),
                    )
                    .weak()
                    .size(10.5),
                );
                ui.add_space(6.0);
                egui::Grid::new("db-apply-summary")
                    .num_columns(2)
                    .spacing([12.0, 5.0])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr("Tabla"));
                        ui.label(RichText::new(&self.table).strong());
                        ui.end_row();
                        ui.label(crate::i18n::tr("Origen"));
                        ui.label(&self.source_label);
                        ui.end_row();
                        ui.label(crate::i18n::tr("Dirección"));
                        ui.label(self.direction.label());
                        ui.end_row();
                        ui.label(crate::i18n::tr("Destino"));
                        ui.label(&self.target_label);
                        ui.end_row();
                        ui.label(crate::i18n::tr("Sentencias"));
                        ui.label(self.statements.to_string());
                        ui.end_row();
                        ui.label(crate::i18n::tr("Riesgo"));
                        ui.label(crate::trf!("{} no destructiva(s), {} potencialmente destructiva(s), {} destructiva(s), {} manual(es)", _0 = self.risk.safe, _1 = self.risk.potentially_destructive, _2 = self.risk.destructive, _3 = self.risk.unsupported));
                        ui.end_row();
                    });
                if self.target.engine == DbEngine::MySql {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("MySQL: las sentencias DDL pueden provocar commits implícitos; no se afirmará rollback sin verificarlo."),
                        )
                        .weak()
                        .size(10.5),
                    );
                } else {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("Se ejecuta en una transacción; si falla, se intenta ROLLBACK y se informa si se pudo verificar."),
                        )
                        .weak()
                        .size(10.5),
                    );
                }
                ui.add_space(6.0);

                let accent = ui.visuals().selection.bg_fill;
                let footer =
                    92.0 + if self.target.engine == DbEngine::MySql {
                        16.0
                    } else {
                        0.0
                    } + if self.dry_result.is_some() { 20.0 } else { 0.0 };
                let columns_height = (ui.available_height() - footer).max(160.0);
                let column_width = ((ui.available_width() - 20.0) / 2.0).max(200.0);

                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(column_width, columns_height),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            egui::Frame::none()
                                .fill(ui.visuals().faint_bg_color)
                                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(
                                            &mut self.show_sql,
                                            true,
                                            RichText::new(crate::i18n::tr("SQL exacto")).strong().size(10.5),
                                        );
                                        ui.selectable_value(
                                            &mut self.show_sql,
                                            false,
                                            RichText::new(crate::i18n::tr("Resultado esperado")).strong().size(10.5),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    egui::ScrollArea::both()
                                        .id_salt("db-apply-expected")
                                        .auto_shrink([false, false])
                                        .max_height((columns_height - 40.0).max(80.0))
                                        .scroll_bar_visibility(
                                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                        )
                                        .show(ui, |ui| {
                                            let text = if self.show_sql {
                                                &self.script
                                            } else {
                                                &self.expected_ddl
                                            };
                                            ui.add(egui::Label::new(
                                                RichText::new(text).monospace().size(11.0),
                                            ));
                                        });
                                });
                        },
                    );
                    ui.add_space(8.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(column_width, columns_height),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            egui::Frame::none()
                                .fill(ui.visuals().faint_bg_color)
                                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(crate::trf!("RIESGOS Y ADVERTENCIAS ({})", _0 = self.review.len() + self.warnings.len()))
                                        .strong()
                                        .size(10.5)
                                        .color(accent),
                                    );
                                    ui.add_space(4.0);
                                    egui::ScrollArea::vertical()
                                        .id_salt("db-apply-warnings")
                                        .auto_shrink([false, false])
                                        .max_height((columns_height - 40.0).max(80.0))
                                        .scroll_bar_visibility(
                                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                        )
                                        .show(ui, |ui| {
                                            if self.review.is_empty() && self.warnings.is_empty() {
                                                ui.label(RichText::new(crate::i18n::tr("Sin advertencias.")).weak());
                                            } else {
                                                for item in &self.review {
                                                    ui.label(
                                                        RichText::new(format!("- {item}", item = item))
                                                            .color(ui.visuals().warn_fg_color),
                                                    );
                                                }
                                                for warning in &self.warnings {
                                                    ui.label(format!("- {warning}", warning = warning));
                                                }
                                            }
                                        });
                                });
                        },
                    );
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let can_dry =
                        self.dry_task.is_none() && self.target.engine != DbEngine::MySql;
                    if ui
                        .add_enabled(can_dry, egui::Button::new(crate::i18n::tr("Dry run")))
                        .on_hover_text(
                            crate::i18n::tr("Ejecuta el script en una transacción y la revierte para comprobar que es válido."),
                        )
                        .clicked()
                    {
                        action = ApplyAction::DryRun;
                    }
                    if self.dry_task.is_some() {
                        ui.spinner();
                        ui.label(RichText::new(crate::i18n::tr("Ejecutando dry run…")).weak());
                    }
                });
                if self.target.engine == DbEngine::MySql {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("Dry run no disponible para MySQL: el DDL provoca commits implícitos."),
                        )
                        .weak()
                        .size(10.5),
                    );
                }
                if let Some(result) = &self.dry_result {
                    match result {
                        Ok(text) => {
                            ui.colored_label(egui::Color32::from_rgb(70, 190, 120), text);
                        }
                        Err(error) => {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                crate::trf!("Dry run falló: {error}", error = error),
                            );
                        }
                    }
                }
                if self.requires_destructive {
                    ui.checkbox(
                        &mut self.destructive_confirm,
                        crate::i18n::tr("Autorizo las operaciones destructivas marcadas arriba"),
                    );
                }
                if self.risk.unsupported > 0 {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("Las operaciones manuales no se ejecutan: revísalas y aplícalas aparte."),
                        )
                        .weak()
                        .size(10.5),
                    );
                }
                ui.add_space(2.0);
                ui.checkbox(
                    &mut self.confirm,
                    crate::i18n::tr("Entiendo que se aplicarán cambios en la base de datos destino"),
                );
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let apply = egui::Button::new(
                            RichText::new(crate::i18n::tr("Aplicar cambios"))
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(180, 40, 40));
                        let authorized = self.confirm
                            && (!self.requires_destructive || self.destructive_confirm);
                        if ui
                            .add_enabled(authorized && self.dry_task.is_none(), apply)
                            .clicked()
                        {
                            action = ApplyAction::Apply;
                        }
                        if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                            action = ApplyAction::Cancel;
                        }
                    });
                });
            },
        );
        if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            return ApplyAction::Cancel;
        }
        action
    }
}

impl DbUiState {
    pub(super) fn prepare_apply(&mut self, direction: SyncDirection) {
        let Some(table) = self.selected_table.clone() else {
            self.error = Some(crate::i18n::tr("Selecciona una tabla.").to_string());
            return;
        };
        match self.build_apply_prompt(&table, direction) {
            Ok(prompt) => {
                self.apply_prompt = Some(prompt);
                self.error = None;
            }
            Err(error) => {
                self.apply_prompt = None;
                self.error = Some(error);
            }
        }
    }

    fn build_apply_prompt(
        &self,
        table: &str,
        direction: SyncDirection,
    ) -> Result<ApplyPrompt, String> {
        let left = self
            .left
            .meta
            .as_ref()
            .ok_or_else(|| crate::i18n::tr("Falta el esquema izquierdo.").to_string())?;
        let right = self
            .right
            .meta
            .as_ref()
            .ok_or_else(|| crate::i18n::tr("Falta el esquema derecho.").to_string())?;
        let (source, target) = match direction {
            SyncDirection::LeftToRight => (table_meta(left, table), table_meta(right, table)),
            SyncDirection::RightToLeft => (table_meta(right, table), table_meta(left, table)),
        };
        let plan = plan_ddl(&source, &target).map_err(|error| error.to_string())?;
        if plan.is_empty() {
            return Err(crate::i18n::tr("No hay cambios estructurales que aplicar en esta tabla.").to_string());
        }
        let target_side = match direction {
            SyncDirection::LeftToRight => Side::Right,
            SyncDirection::RightToLeft => Side::Left,
        };
        let target_form = &self.side_ref(target_side).form;
        if !target_form.is_ready() {
            return Err(crate::i18n::tr("La conexión destino no está configurada.").to_string());
        }
        let target_profile = target_form.to_profile()?;
        let target_label = format!("{} | {}.{}", target_profile.engine.name(), target.schema, table);
        let source_label = format!("{} | {}.{}", source.engine.name(), source.schema, table);
        let status = self
            .left
            .tables
            .iter()
            .find(|row| row.name == table)
            .map(|row| row.status);
        let risk = plan.risk_counts();
        let review = plan
            .review_items()
            .into_iter()
            .map(|operation| format!("[{}] {}", operation.risk.label(), operation.description))
            .collect::<Vec<_>>();
        let requires_destructive = plan.has_destructive();
        let mut warnings = plan.warnings;
        warnings.insert(
            0,
            crate::i18n::tr("Revisa el SQL: los cambios pueden eliminar columnas, índices o datos.").to_string(),
        );
        let drops_table = matches!(
            (status, direction),
            (Some(TableStatus::OnlyLeft), SyncDirection::RightToLeft)
                | (Some(TableStatus::OnlyRight), SyncDirection::LeftToRight)
        );
        if drops_table {
            warnings.insert(
                0,
                crate::trf!("La tabla '{table}' solo existe en el destino y se eliminará.", table = table),
            );
        }
        let expected_ddl = match direction {
            SyncDirection::LeftToRight => left.tables.get(table),
            SyncDirection::RightToLeft => right.tables.get(table),
        }
        .map(|table| table.canonical_ddl())
        .unwrap_or_else(|| crate::i18n::tr("-- La tabla se eliminará del destino.").to_string());
        Ok(ApplyPrompt {
            table: table.to_string(),
            direction,
            target: target_profile,
            target_label,
            source_label,
            script: plan.sql,
            expected_ddl,
            warnings,
            risk,
            review,
            requires_destructive,
            destructive_confirm: false,
            statements: plan.statements,
            confirm: false,
            show_sql: true,
            dry_task: None,
            dry_result: None,
        })
    }

    pub(super) fn apply_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.apply_prompt.as_mut() else {
            return;
        };
        match prompt.show(ctx) {
            ApplyAction::None => {}
            ApplyAction::Cancel => {
                let dry_running = self
                    .apply_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.dry_task.is_some());
                if dry_running {
                    self.cancel_all();
                } else {
                    self.apply_prompt = None;
                }
            }
            ApplyAction::DryRun => self.start_dry_run(ctx),
            ApplyAction::Apply => {
                let target = prompt.target.clone();
                let script = prompt.script.clone();
                let table = prompt.table.clone();
                let direction = prompt.direction;
                self.apply_prompt = None;
                self.start_apply(target, script, table, direction, ctx);
            }
        }
    }

    fn start_dry_run(&mut self, ctx: &egui::Context) {
        let task = self.next_task();
        let (target, script) = {
            let Some(prompt) = self.apply_prompt.as_mut() else {
                return;
            };
            if prompt.dry_task.is_some() || prompt.target.engine == DbEngine::MySql {
                return;
            }
            let target = prompt.target.clone();
            let script = prompt.script.clone();
            prompt.dry_task = Some(task);
            prompt.dry_result = None;
            (target, script)
        };
        let cancel = CancellationToken::new();
        self.running = true;
        self.error = None;
        self.status = crate::i18n::tr("Ejecutando dry run…").to_string();
        self.cancel = Some(cancel.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            if let Some(prompt) = self.apply_prompt.as_mut() {
                prompt.dry_task = None;
            }
            return;
        };
        runtime.spawn(async move {
            let result = dry_run_ddl(target, script, cancel)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::DryRunFinished { task, result });
            ctx.request_repaint();
        });
    }

    fn start_apply(
        &mut self,
        target: DbProfile,
        script: String,
        table: String,
        direction: SyncDirection,
        ctx: &egui::Context,
    ) {
        self.cancel_all();
        self.apply_prompt = None;
        self.running = true;
        self.error = None;
        self.status = crate::trf!("Aplicando cambios en '{table}' ({})…", table = table, _0 = direction.label());
        let cancel = CancellationToken::new();
        let task = self.next_task();
        self.apply_task = Some(task);
        self.cancel = Some(cancel.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            self.apply_task = None;
            return;
        };
        runtime.spawn(async move {
            let result = apply_ddl(target, script, cancel)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::Applied { task, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn generate_script(&mut self, ctx: &egui::Context, include_dml: bool) {
        let (Some(left), Some(right)) = (self.left.meta.as_ref(), self.right.meta.as_ref()) else {
            self.error = Some(crate::i18n::tr("Faltan los esquemas comparados.").to_string());
            return;
        };
        let left = left.clone();
        let right = right.clone();
        let plan = self.grid.plan.clone();
        let store = self.grid.store().cloned();
        let direction = self.direction;
        let dml_requested = include_dml;
        let include_dml = include_dml
            && plan
                .as_ref()
                .is_some_and(|plan| plan.mode == DiffMode::Merge);
        let Some(runtime) = self.ensure_runtime() else {
            return;
        };
        let handle = runtime.handle().clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.running = true;
        self.error = None;
        self.status = crate::i18n::tr("Generando script SQL…").to_string();
        std::thread::spawn(move || {
            let result = generate_script_file(
                &handle,
                &left,
                &right,
                plan.as_ref(),
                store.as_deref(),
                direction,
                include_dml,
                true,
                dml_requested,
            )
            .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::ScriptReady { result });
            ctx.request_repaint();
        });
    }

    pub(super) fn script_window(&mut self, ctx: &egui::Context) {
        let mut remove = false;
        let mut save = false;
        if let Some(viewer) = self.script.as_mut() {
            let action = viewer.show(ctx);
            if action.copy {
                if let Some(text) = viewer.copy_text() {
                    ctx.copy_text(text);
                }
            }
            if action.save {
                save = true;
            }
            if action.close {
                remove = true;
            }
        }
        if save {
            if let Some(viewer) = self.script.as_ref() {
                let source = viewer.file.path.clone();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("SQL", &["sql"])
                    .set_file_name("sincronizacion.sql")
                    .save_file()
                {
                    let tx = self.tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let result = copy_file_atomic(&source, &path)
                            .map(|_| path)
                            .map_err(|error| error.to_string());
                        let _ = tx.send(UiMsg::Saved(result));
                        ctx.request_repaint();
                    });
                }
            }
        }
        if remove {
            self.script = None;
        }
    }
}

pub(super) async fn dry_run_ddl(
    target: DbProfile,
    script: String,
    cancel: CancellationToken,
) -> Result<String, DbError> {
    let pool = DbPool::connect_write(&target, &cancel).await?;
    pool.execute_dry_run(&script, &cancel).await?;
    drop(pool);
    Ok(crate::i18n::tr("Dry run correcto: los cambios se revirtieron y no se guardó nada.").to_string())
}

pub(super) async fn apply_ddl(
    target: DbProfile,
    script: String,
    cancel: CancellationToken,
) -> Result<crate::db::ApplyOutcome, DbError> {
    let pool = DbPool::connect_write(&target, &cancel).await?;
    let outcome = pool.execute_script(&script, &cancel).await;
    drop(pool);
    Ok(outcome)
}
