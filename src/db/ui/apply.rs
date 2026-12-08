//! Ventanas de aplicación de DDL: confirmación, dry run y visor de script.

use eframe::egui::{self, text::LayoutJob, FontId, RichText, TextFormat, Ui};
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::diff::{
    generate_ddl_script, generate_sync_script, SyncDirection, SyncOptions,
    DEFAULT_INSERT_BATCH_SIZE,
};
use crate::db::model::DbEngine;
use crate::db::profile::DbProfile;
use crate::db::DbError;
use crate::highlight::{self, Highlighted};

use super::conn_modal::Side;
use super::schema::table_meta;
use super::state::{ApplyAction, ScriptAction, TableStatus, UiMsg};
use super::DbUiState;

pub(super) struct ScriptViewer {
    pub(super) sql: String,
    /// Rangos de bytes de cada línea, para no repartir el script en cada fotograma.
    pub(super) line_ranges: Vec<(usize, usize)>,
    pub(super) max_chars: usize,
    pub(super) warnings: Vec<String>,
    pub(super) statements: usize,
    pub(super) highlighted: Option<Highlighted>,
    pub(super) open: bool,
    pub(super) saved: Option<String>,
}

impl ScriptViewer {
    pub(super) fn new(script: crate::db::diff::SyncScript) -> Self {
        let sql = script.sql;
        let mut line_ranges = Vec::new();
        let mut max_chars = 0usize;
        let mut start = 0usize;
        for segment in sql.split_inclusive('\n') {
            let end = start + segment.len();
            let line_end = end.saturating_sub(usize::from(segment.ends_with('\n')));
            if let Some(line) = sql.get(start..line_end) {
                max_chars = max_chars.max(line.chars().count());
            }
            line_ranges.push((start, line_end));
            start = end;
        }
        Self {
            highlighted: highlight::highlight(&sql, "sincronizacion.sql"),
            sql,
            line_ranges,
            max_chars,
            warnings: script.warnings,
            statements: script.statements,
            open: true,
            saved: None,
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ScriptAction {
        let mut action = ScriptAction::default();
        let mut open = self.open;
        egui::Window::new("Script SQL de sincronización")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_size([940.0, 660.0])
            .min_size([620.0, 420.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copiar al portapapeles").clicked() {
                        action.copy = true;
                    }
                    if ui.button("Guardar como .sql…").clicked() {
                        action.save = true;
                    }
                    ui.separator();
                    ui.label(RichText::new(format!("{} sentencia(s)", self.statements)).weak());
                    if let Some(saved) = &self.saved {
                        ui.label(RichText::new(saved).weak());
                    }
                });
                if !self.warnings.is_empty() {
                    egui::CollapsingHeader::new(format!(
                        "Advertencias antes de ejecutar ({})",
                        self.warnings.len()
                    ))
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("db-script-warnings")
                            .auto_shrink([false, true])
                            .max_height(180.0)
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .show(ui, |ui| {
                                for warning in &self.warnings {
                                    ui.label(format!("- {warning}"));
                                }
                            });
                    });
                }
                ui.separator();
                self.show_sql(ui);
            });
        self.open = open;
        if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            action.close = true;
        }
        action
    }

    fn show_sql(&self, ui: &mut Ui) {
        if self.line_ranges.is_empty() {
            ui.label(RichText::new("(el script está vacío)").weak());
            return;
        }
        let dark = ui.visuals().dark_mode;
        let font = FontId::monospace(12.0);
        let min_width = self.max_chars as f32 * 7.2 + 12.0;
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show_rows(ui, 18.0, self.line_ranges.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(&(start, end)) = self.line_ranges.get(index) else {
                        continue;
                    };
                    let line = self.sql.get(start..end).unwrap_or("");
                    let background = if line.starts_with("+++") || line.starts_with("---") {
                        egui::Color32::TRANSPARENT
                    } else if line.starts_with('+') {
                        egui::Color32::from_rgba_unmultiplied(60, 190, 120, 40)
                    } else if line.starts_with('-') {
                        egui::Color32::from_rgba_unmultiplied(240, 90, 90, 40)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(min_width.max(ui.available_width()), 18.0),
                        egui::Sense::hover(),
                    );
                    if background != egui::Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 0.0, background);
                    }
                    let mut job = LayoutJob::default();
                    job.wrap.max_width = f32::INFINITY;
                    if let Some(spans) = self
                        .highlighted
                        .as_ref()
                        .and_then(|highlight| highlight.lines.get(index))
                    {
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
                    } else {
                        job.append(
                            line,
                            0.0,
                            TextFormat {
                                font_id: font.clone(),
                                color: ui.visuals().text_color(),
                                ..Default::default()
                            },
                        );
                    }
                    let galley = ui.fonts(|fonts| fonts.layout_job(job));
                    ui.painter().galley(
                        egui::pos2(rect.left() + 4.0, rect.top()),
                        galley,
                        ui.visuals().text_color(),
                    );
                }
            });
    }
}

pub(super) struct ApplyPrompt {
    pub(super) table: String,
    pub(super) direction: SyncDirection,
    pub(super) target: DbProfile,
    pub(super) target_label: String,
    pub(super) script: String,
    pub(super) expected_ddl: String,
    pub(super) warnings: Vec<String>,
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
        egui::Window::new("Aplicar cambios estructurales")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .fixed_size([820.0, 600.0])
            .resizable(false)
            .scroll(true)
            .show(ctx, |ui| {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "Esta acción modificará la base de datos destino.",
                );
                ui.label(
                    RichText::new(
                        "Una vez iniciada, la aplicación del script no se puede cancelar.",
                    )
                    .weak()
                    .size(10.5),
                );
                ui.add_space(6.0);
                egui::Grid::new("db-apply-summary")
                    .num_columns(2)
                    .spacing([12.0, 5.0])
                    .show(ui, |ui| {
                        ui.label("Tabla");
                        ui.label(RichText::new(&self.table).strong());
                        ui.end_row();
                        ui.label("Dirección");
                        ui.label(self.direction.label());
                        ui.end_row();
                        ui.label("Destino");
                        ui.label(&self.target_label);
                        ui.end_row();
                        ui.label("Sentencias");
                        ui.label(self.statements.to_string());
                        ui.end_row();
                    });
                if self.target.engine == DbEngine::MySql {
                    ui.label(
                        RichText::new(
                            "MySQL: las sentencias DDL pueden provocar commits implícitos y no ser reversibles.",
                        )
                        .weak()
                        .size(10.5),
                    );
                }
                ui.add_space(6.0);

                let accent = ui.visuals().selection.bg_fill;
                let footer = 92.0
                    + if self.target.engine == DbEngine::MySql {
                        16.0
                    } else {
                        0.0
                    }
                    + if self.dry_result.is_some() { 20.0 } else { 0.0 };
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
                                            RichText::new("SQL exacto").strong().size(10.5),
                                        );
                                        ui.selectable_value(
                                            &mut self.show_sql,
                                            false,
                                            RichText::new("Resultado esperado")
                                                .strong()
                                                .size(10.5),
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
                                        RichText::new(format!(
                                            "ADVERTENCIAS ({})",
                                            self.warnings.len()
                                        ))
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
                                            if self.warnings.is_empty() {
                                                ui.label(
                                                    RichText::new("Sin advertencias.").weak(),
                                                );
                                            } else {
                                                for warning in &self.warnings {
                                                    ui.label(format!("- {warning}"));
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
                        .add_enabled(can_dry, egui::Button::new("Dry run"))
                        .on_hover_text(
                            "Ejecuta el script en una transacción y la revierte para comprobar que es válido.",
                        )
                        .clicked()
                    {
                        action = ApplyAction::DryRun;
                    }
                    if self.dry_task.is_some() {
                        ui.spinner();
                        ui.label(RichText::new("Ejecutando dry run…").weak());
                    }
                });
                if self.target.engine == DbEngine::MySql {
                    ui.label(
                        RichText::new(
                            "Dry run no disponible para MySQL: el DDL provoca commits implícitos.",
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
                                format!("Dry run falló: {error}"),
                            );
                        }
                    }
                }
                ui.add_space(2.0);
                ui.checkbox(
                    &mut self.confirm,
                    "Entiendo que se aplicarán cambios en la base de datos destino",
                );
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let apply = egui::Button::new(
                            RichText::new("Aplicar cambios")
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(180, 40, 40));
                        if ui
                            .add_enabled(self.confirm && self.dry_task.is_none(), apply)
                            .clicked()
                        {
                            action = ApplyAction::Apply;
                        }
                        if ui.button("Cancelar").clicked() {
                            action = ApplyAction::Cancel;
                        }
                    });
                });
            });
        if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            return ApplyAction::Cancel;
        }
        action
    }
}

impl DbUiState {
    pub(super) fn prepare_apply(&mut self, direction: SyncDirection) {
        let Some(table) = self.selected_table.clone() else {
            self.error = Some("Selecciona una tabla.".to_string());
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
            .ok_or_else(|| "Falta el esquema izquierdo.".to_string())?;
        let right = self
            .right
            .meta
            .as_ref()
            .ok_or_else(|| "Falta el esquema derecho.".to_string())?;
        let (source, target) = match direction {
            SyncDirection::LeftToRight => (table_meta(left, table), table_meta(right, table)),
            SyncDirection::RightToLeft => (table_meta(right, table), table_meta(left, table)),
        };
        let options = SyncOptions {
            direction,
            insert_batch_size: DEFAULT_INSERT_BATCH_SIZE,
            include_ddl: true,
            include_dml: false,
        };
        let script =
            generate_ddl_script(&source, &target, &options).map_err(|error| error.to_string())?;
        if script.is_empty() {
            return Err("No hay cambios estructurales que aplicar en esta tabla.".to_string());
        }
        let target_side = match direction {
            SyncDirection::LeftToRight => Side::Right,
            SyncDirection::RightToLeft => Side::Left,
        };
        let target_form = &self.side_ref(target_side).form;
        if !target_form.is_ready() {
            return Err("La conexión destino no está configurada.".to_string());
        }
        let target_profile = target_form.to_profile()?;
        let target_label = format!(
            "{} | {}.{}",
            target_profile.engine.name(),
            target.schema,
            table
        );
        let status = self
            .left
            .tables
            .iter()
            .find(|row| row.name == table)
            .map(|row| row.status);
        let mut warnings = script.warnings;
        warnings.insert(
            0,
            "Revisa el SQL: los cambios pueden eliminar columnas, índices o datos.".to_string(),
        );
        let drops_table = matches!(
            (status, direction),
            (Some(TableStatus::OnlyLeft), SyncDirection::RightToLeft)
                | (Some(TableStatus::OnlyRight), SyncDirection::LeftToRight)
        );
        if drops_table {
            warnings.insert(
                0,
                format!("La tabla '{table}' solo existe en el destino y se eliminará."),
            );
        }
        let expected_ddl = match direction {
            SyncDirection::LeftToRight => left.tables.get(table),
            SyncDirection::RightToLeft => right.tables.get(table),
        }
        .map(|table| table.canonical_ddl())
        .unwrap_or_else(|| "-- La tabla se eliminará del destino.".to_string());
        Ok(ApplyPrompt {
            table: table.to_string(),
            direction,
            target: target_profile,
            target_label,
            script: script.sql,
            expected_ddl,
            warnings,
            statements: script.statements,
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
        self.status = "Ejecutando dry run…".to_string();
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
        self.status = format!("Aplicando cambios en '{table}' ({})…", direction.label());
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

    pub(super) fn generate_script(&mut self, include_dml: bool) {
        let (Some(left), Some(right)) = (self.left.meta.as_ref(), self.right.meta.as_ref()) else {
            self.error = Some("Faltan los esquemas comparados.".to_string());
            return;
        };
        let options = SyncOptions {
            direction: self.direction,
            insert_batch_size: DEFAULT_INSERT_BATCH_SIZE,
            include_ddl: true,
            include_dml: include_dml && self.grid.plan.is_some(),
        };
        let result = if let Some(plan) = self.grid.plan.as_ref() {
            generate_sync_script(left, right, plan, &self.grid.rows, &options)
        } else {
            let mut options = options;
            options.include_dml = false;
            let (source, target) = match self.direction {
                SyncDirection::LeftToRight => (left, right),
                SyncDirection::RightToLeft => (right, left),
            };
            generate_ddl_script(source, target, &options)
        };
        match result {
            Ok(script) => {
                self.script = Some(ScriptViewer::new(script));
                self.error = None;
                self.status = "Script generado. Revísalo antes de ejecutarlo.".to_string();
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn script_window(&mut self, ctx: &egui::Context) {
        let mut remove = false;
        let mut save = false;
        if let Some(viewer) = self.script.as_mut() {
            let action = viewer.show(ctx);
            if action.copy {
                ctx.copy_text(viewer.sql.clone());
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
                let sql = viewer.sql.clone();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("SQL", &["sql"])
                    .set_file_name("sincronizacion.sql")
                    .save_file()
                {
                    let tx = self.tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let result = std::fs::write(&path, sql)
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
    pool.execute_dry_run(&script).await?;
    drop(pool);
    Ok("Dry run correcto: los cambios se revirtieron y no se guardó nada.".to_string())
}

pub(super) async fn apply_ddl(
    target: DbProfile,
    script: String,
    cancel: CancellationToken,
) -> Result<(), DbError> {
    let pool = DbPool::connect_write(&target, &cancel).await?;
    pool.execute_raw(&script).await?;
    drop(pool);
    Ok(())
}
