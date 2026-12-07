//! Integración de la comparación de bases de datos en `eframe`/`egui`.
//!
//! Toda la E/S (conexión, introspección, data diff y guardado del script) se
//! ejecuta en un runtime Tokio o en hilos de fondo. La interfaz solo consume
//! eventos y dibuja las filas visibles de la grilla.

pub mod conn_modal;
pub mod data_grid;
pub mod schema_view;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, text::LayoutJob, Align, FontId, Layout, RichText, TextFormat, Ui};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::error::TryRecvError as TokioTryRecvError;
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::diff::{
    build_plan, data_diff_channel, diff_schemas, generate_ddl_script, generate_sync_script,
    run_data_diff, DataDiffEvent, DataDiffOptions, DataDiffPlan, DiffStats, SchemaDiffResult,
    SyncDirection, SyncOptions, TableChange, DEFAULT_INSERT_BATCH_SIZE,
};
use crate::db::introspect::{DbIntrospector, SchemaIntrospector};
use crate::db::model::{DbEngine, SchemaMeta, TableKind};
use crate::db::profile::{self, DbProfile, SecretKind, SshAuth};
use crate::db::{DataSide, DbError};
use crate::highlight::{self, Highlighted};
use crate::icons::{paint_icon, Icon};

pub use conn_modal::{ConnAction, ConnModal, ConnTarget, ConnectionForm, Side};
pub use data_grid::{DataGridState, DiffFilter};
pub use schema_view::{SchemaMode, SchemaViewState};

/// Pestaña activa de la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DbTab {
    Connections,
    Schema,
    Data,
}

/// Estado de una de las dos conexiones.
#[derive(Default)]
struct SideState {
    form: ConnectionForm,
    profile_index: Option<usize>,
    schemas: Vec<String>,
    schema: String,
    meta: Option<SchemaMeta>,
    tables: Vec<TableRow>,
    status: String,
    error: Option<String>,
    busy: bool,
    cancel: Option<CancellationToken>,
    /// Identificador de la prueba de conexión en curso (0 = ninguna).
    test_task: u64,
    /// Conexión reutilizable para introspección y data diff.
    introspector: Option<Arc<DbIntrospector>>,
}

impl SideState {
    fn cancel_test(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.test_task = 0;
        self.busy = false;
    }

    fn reset_connection(&mut self) {
        self.meta = None;
        self.schemas.clear();
        self.schema.clear();
        self.tables.clear();
        self.status.clear();
        self.error = None;
        self.introspector = None;
        self.cancel_test();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableStatus {
    Same,
    OnlyLeft,
    OnlyRight,
    Modified,
}

impl TableStatus {
    fn label(self) -> &'static str {
        match self {
            TableStatus::Same => "igual",
            TableStatus::OnlyLeft => "solo izquierda",
            TableStatus::OnlyRight => "solo derecha",
            TableStatus::Modified => "modificada",
        }
    }

    fn icon(self) -> Icon {
        match self {
            TableStatus::Same => Icon::Eq,
            TableStatus::OnlyLeft => Icon::TriL,
            TableStatus::OnlyRight => Icon::TriR,
            TableStatus::Modified => Icon::Neq,
        }
    }
}

#[derive(Debug, Clone)]
struct TableRow {
    name: String,
    kind: TableKind,
    status: TableStatus,
    columns: usize,
}

impl TableRow {
    fn kind_label(&self) -> &'static str {
        match self.kind {
            TableKind::Table => "tabla",
            TableKind::View => "vista",
        }
    }
}

/// Resultado de la introspección de ambos lados.
struct Introspection {
    left_introspector: Arc<DbIntrospector>,
    right_introspector: Arc<DbIntrospector>,
    left_schemas: Vec<String>,
    right_schemas: Vec<String>,
    left_meta: SchemaMeta,
    right_meta: SchemaMeta,
    result: SchemaDiffResult,
    left_schema: String,
    right_schema: String,
}

/// Mensajes que llegan desde las tareas de fondo.
enum UiMsg {
    Tested {
        side: Side,
        task: u64,
        result: Result<Vec<String>, String>,
    },
    Introspected {
        task: u64,
        result: Box<Result<Introspection, String>>,
    },
    DataFinished {
        task: u64,
        result: Result<DiffStats, String>,
    },
    Applied {
        task: u64,
        result: Result<(), String>,
    },
    DryRunFinished {
        task: u64,
        result: Result<String, String>,
    },
    ManagerTested {
        task: u64,
        result: Result<Vec<String>, String>,
    },
    Saved(Result<PathBuf, String>),
    ProfilesSaved(Result<(), String>),
}

#[derive(Default)]
struct ScriptAction {
    copy: bool,
    save: bool,
    close: bool,
}

struct ScriptViewer {
    sql: String,
    /// Rangos de bytes de cada línea, para no repartir el script en cada fotograma.
    line_ranges: Vec<(usize, usize)>,
    max_chars: usize,
    warnings: Vec<String>,
    statements: usize,
    highlighted: Option<Highlighted>,
    open: bool,
    saved: Option<String>,
}

impl ScriptViewer {
    fn new(script: crate::db::diff::SyncScript) -> Self {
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

    fn show(&mut self, ctx: &egui::Context) -> ScriptAction {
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

struct ApplyPrompt {
    table: String,
    direction: SyncDirection,
    target: DbProfile,
    target_label: String,
    script: String,
    expected_ddl: String,
    warnings: Vec<String>,
    statements: usize,
    confirm: bool,
    show_sql: bool,
    dry_task: Option<u64>,
    dry_result: Option<Result<String, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApplyAction {
    None,
    Cancel,
    Apply,
    DryRun,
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

/// Estado completo de la interfaz de comparación de bases de datos.
pub struct DbUiState {
    profiles: Vec<DbProfile>,
    left: SideState,
    right: SideState,
    modal: Option<ConnModal>,
    schema: Option<SchemaViewState>,
    schema_mode: SchemaMode,
    grid: DataGridState,
    direction: SyncDirection,
    tab: DbTab,
    table_search: String,
    selected_table: Option<String>,
    manual_key: String,
    status: String,
    error: Option<String>,
    running: bool,
    cancel: Option<CancellationToken>,
    rx: Receiver<UiMsg>,
    tx: Sender<UiMsg>,
    runtime: Option<Runtime>,
    data_rx: Option<tokio::sync::mpsc::Receiver<DataDiffEvent>>,
    script: Option<ScriptViewer>,
    apply_prompt: Option<ApplyPrompt>,
    /// Contador de tareas para descartar resultados obsoletos tras cancelar.
    task_seq: u64,
    introspection_task: Option<u64>,
    data_task: Option<u64>,
    apply_task: Option<u64>,
    refresh_after_apply: bool,
    manager_open: bool,
    manager_search: String,
    manager_selected: Option<usize>,
    manager_testing: bool,
    manager_test_result: Option<Result<String, String>>,
    manager_test_profile: Option<String>,
    manager_test_task: Option<u64>,
    manager_delete: Option<usize>,
    open_requested: bool,
    #[cfg(test)]
    row_rects: Vec<(String, egui::Rect)>,
}

impl Default for DbUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl DbUiState {
    /// Crea el estado cargando los perfiles guardados (sin secretos).
    pub fn new() -> Self {
        highlight::prewarm();
        Self::with_profiles(profile::load_profiles())
    }

    /// Variante para pruebas: no toca el disco.
    pub fn with_profiles(profiles: Vec<DbProfile>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            profiles,
            left: SideState::default(),
            right: SideState::default(),
            modal: None,
            schema: None,
            schema_mode: SchemaMode::SideBySide,
            grid: DataGridState::default(),
            direction: SyncDirection::LeftToRight,
            tab: DbTab::Connections,
            table_search: String::new(),
            selected_table: None,
            manual_key: String::new(),
            status: "Elige o crea una conexión a cada lado y pulsa «Conectar y comparar esquema»."
                .to_string(),
            error: None,
            running: false,
            cancel: None,
            rx,
            tx,
            runtime: None,
            data_rx: None,
            script: None,
            apply_prompt: None,
            task_seq: 0,
            introspection_task: None,
            data_task: None,
            apply_task: None,
            refresh_after_apply: false,
            manager_open: false,
            manager_search: String::new(),
            manager_selected: None,
            manager_testing: false,
            manager_test_result: None,
            manager_test_profile: None,
            manager_test_task: None,
            manager_delete: None,
            open_requested: false,
            #[cfg(test)]
            row_rects: Vec::new(),
        }
    }

    /// Dibuja la comparación de bases de datos en la vista principal.
    ///
    /// Reemplaza a la vista de carpetas/archivos: no se dibujan ambas a la vez.
    pub fn show_main(&mut self, ui: &mut Ui, active: &mut bool) {
        self.poll(ui.ctx());
        if !*active {
            return;
        }
        self.window_ui(ui);
    }

    /// Dibuja los diálogos flotantes de la comparación (conexión y script).
    pub fn show_child_windows(&mut self, ctx: &egui::Context) {
        self.modal_window_for(ctx, false);
        self.script_window(ctx);
        self.apply_window(ctx);
    }

    /// Abre el administrador de conexiones.
    pub fn open_manager(&mut self) {
        self.manager_open = true;
        self.manager_delete = None;
        if self.manager_selected.is_none() && !self.profiles.is_empty() {
            self.manager_selected = Some(0);
        }
    }

    /// Abre el administrador directamente en el diálogo de nueva conexión.
    pub fn open_new_connection(&mut self) {
        self.manager_open = true;
        self.manager_delete = None;
        self.modal = Some(ConnModal::manager(ConnectionForm::default()));
    }

    /// Consume la petición de abrir la vista del comparador.
    pub fn take_open_request(&mut self) -> bool {
        std::mem::take(&mut self.open_requested)
    }

    /// Ventana de administración de conexiones.
    pub fn show_manager(&mut self, ctx: &egui::Context) {
        if !self.manager_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new("Administrar conexiones")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(true)
            .default_size([920.0, 600.0])
            .show(ctx, |ui| self.manager_ui(ui, &mut close));
        if !open || close {
            self.manager_open = false;
            self.manager_delete = None;
            if self.manager_test_task.is_some() {
                self.cancel_all();
            }
            if self
                .modal
                .as_ref()
                .is_some_and(|modal| modal.target == ConnTarget::Manager)
            {
                self.modal = None;
            }
        }
        if self.manager_open {
            self.modal_window_for(ctx, true);
        }
    }

    fn manager_ui(&mut self, ui: &mut Ui, close: &mut bool) {
        let ctx = ui.ctx().clone();

        // Cabecera: título, contador y acciones principales.
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Conexiones de base de datos")
                    .strong()
                    .size(15.0),
            );
            ui.label(
                RichText::new(format!("· {} guardada(s)", self.profiles.len()))
                    .weak()
                    .size(11.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cerrar").clicked() {
                    *close = true;
                }
                if ui.button("Nueva conexión…").clicked() {
                    self.modal = Some(ConnModal::manager(ConnectionForm::default()));
                }
            });
        });
        ui.add_space(4.0);

        // Buscador.
        ui.horizontal(|ui| {
            ui.label(RichText::new("Buscar").weak().size(11.0));
            ui.add(
                egui::TextEdit::singleline(&mut self.manager_search)
                    .desired_width(320.0)
                    .hint_text("Nombre, motor, host o archivo…"),
            );
            if !self.manager_search.is_empty() && ui.small_button("Limpiar").clicked() {
                self.manager_search.clear();
            }
        });
        ui.separator();

        let needle = self.manager_search.trim().to_lowercase();
        let rows = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, profile)| {
                needle.is_empty()
                    || profile.name.to_lowercase().contains(&needle)
                    || profile.engine.name().to_lowercase().contains(&needle)
                    || profile.host.to_lowercase().contains(&needle)
                    || profile
                        .path
                        .as_deref()
                        .is_some_and(|path| path.to_lowercase().contains(&needle))
            })
            .map(|(index, profile)| (index, profile.clone()))
            .collect::<Vec<_>>();
        let mut selected = self.manager_selected;
        let mut test_request = None;
        let mut edit_request = None;
        let mut delete_request = None;
        let mut delete_now = None;
        let mut use_side = None;

        let manager_height = (ui.available_height() - 4.0).max(220.0);
        ui.horizontal_top(|ui| {
            // Panel izquierdo: lista de conexiones.
            ui.allocate_ui_with_layout(
                egui::vec2(310.0, manager_height),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.label(RichText::new("Guardadas").strong().size(12.0));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("db-manager-list")
                        .auto_shrink([false, false])
                        .max_height((manager_height - 28.0).max(120.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if self.profiles.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "Todavía no hay conexiones.\nUsa «Nueva conexión…».",
                                    )
                                    .weak(),
                                );
                            } else if rows.is_empty() {
                                ui.label(RichText::new("Ninguna coincide con la búsqueda.").weak());
                            }
                            for (index, profile) in &rows {
                                let label =
                                    format!("{}  ·  {}", profile.name, profile.engine.name());
                                if ui
                                    .selectable_label(selected == Some(*index), label)
                                    .clicked()
                                {
                                    selected = Some(*index);
                                    self.manager_test_result = None;
                                    self.manager_test_profile = None;
                                    self.manager_delete = None;
                                }
                            }
                        });
                },
            );
            ui.separator();

            // Panel derecho: detalle y acciones.
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let Some(index) = selected else {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Selecciona una conexión para ver su información.").weak(),
                    );
                    return;
                };
                let Some(profile) = self.profiles.get(index).cloned() else {
                    return;
                };

                ui.horizontal(|ui| {
                    ui.label(RichText::new(&profile.name).strong().size(15.0));
                    ui.label(RichText::new(profile.engine.name()).weak().size(11.0));
                });
                ui.add_space(4.0);

                let detail_height = (manager_height - 190.0).max(120.0);
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("db-manager-detail-scroll")
                            .auto_shrink([false, false])
                            .max_height(detail_height)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::Grid::new("db-manager-detail")
                                    .num_columns(2)
                                    .spacing([14.0, 5.0])
                                    .show(ui, |ui| {
                                        for (label, value) in
                                            DbUiState::profile_detail_rows(&profile)
                                        {
                                            ui.label(RichText::new(label).weak().size(11.0));
                                            ui.label(RichText::new(value).size(11.0));
                                            ui.end_row();
                                        }
                                    });
                            });
                    });
                ui.add_space(4.0);

                // Estado de la prueba de conexión.
                if self.manager_testing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Probando la conexión…").weak());
                    });
                } else if let Some(result) = &self.manager_test_result {
                    egui::Frame::none()
                        .fill(ui.visuals().extreme_bg_color)
                        .rounding(3.0)
                        .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                        .show(ui, |ui| match result {
                            Ok(text) => {
                                ui.colored_label(egui::Color32::from_rgb(70, 190, 120), text);
                            }
                            Err(error) => {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    format!("No se pudo conectar: {error}"),
                                );
                            }
                        });
                }
                ui.add_space(4.0);

                // Acciones de la conexión.
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!self.manager_testing, egui::Button::new("Probar conexión"))
                        .clicked()
                    {
                        test_request = Some(index);
                    }
                    if ui.button("Editar…").clicked() {
                        edit_request = Some(index);
                    }
                    if ui.button("Eliminar").clicked() {
                        delete_request = Some(index);
                    }
                });
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Usar en la comparación:").weak().size(11.0));
                    if ui.button("Izquierda").clicked() {
                        use_side = Some(Side::Left);
                    }
                    if ui.button("Derecha").clicked() {
                        use_side = Some(Side::Right);
                    }
                });

                if self.manager_delete == Some(index) {
                    ui.add_space(2.0);
                    egui::Frame::none()
                        .fill(ui.visuals().extreme_bg_color)
                        .rounding(3.0)
                        .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                        .show(ui, |ui| {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                format!("¿Eliminar la conexión «{}»?", profile.name),
                            );
                            ui.horizontal(|ui| {
                                if ui.button("Sí, eliminar").clicked() {
                                    delete_now = Some(index);
                                }
                                if ui.button("Cancelar").clicked() {
                                    self.manager_delete = None;
                                }
                            });
                        });
                }
            });
        });

        if selected != self.manager_selected {
            self.manager_selected = selected;
            self.manager_test_result = None;
            self.manager_test_profile = None;
            self.manager_delete = None;
        }
        if let Some(index) = test_request {
            if let Some(profile) = self.profiles.get(index).cloned() {
                self.start_manager_test(profile, &ctx);
            }
        }
        if let Some(index) = edit_request {
            if let Some(profile) = self.profiles.get(index).cloned() {
                self.modal = Some(ConnModal::manager(ConnectionForm::from_profile(&profile)));
            }
        }
        if let Some(index) = delete_request {
            self.manager_delete = Some(index);
        }
        if let Some(index) = delete_now {
            self.delete_manager_profile(index, &ctx);
        }
        if let Some(side) = use_side {
            self.use_manager_profile(side);
        }
    }

    /// Libera túneles, cancela tareas y cierra los diálogos al salir de la vista.
    pub fn leave(&mut self) {
        let was_running = self.running || self.left.busy || self.right.busy;
        self.cancel_all();
        self.left.introspector = None;
        self.right.introspector = None;
        self.modal = None;
        self.script = None;
        self.apply_prompt = None;
        if !was_running {
            self.status = "Listo para comparar.".to_string();
        }
    }

    /// Procesa los eventos pendientes de las tareas de fondo.
    pub fn poll(&mut self, ctx: &egui::Context) {
        // Primero se vacían los lotes de datos: el mensaje final puede llegar
        // antes que el último `Finished` y no debe dejar filas sin consumir.
        let mut disconnected = false;
        let mut processed = 0usize;
        if let Some(receiver) = self.data_rx.as_mut() {
            while processed < 64 {
                match receiver.try_recv() {
                    Ok(DataDiffEvent::Chunk(rows)) => {
                        self.grid.push_rows(rows);
                        processed += 1;
                    }
                    Ok(DataDiffEvent::Checksum(stats)) => {
                        self.grid.checksum = Some(stats);
                    }
                    Ok(DataDiffEvent::Finished(stats)) => {
                        self.grid.finish(stats);
                    }
                    Err(TokioTryRecvError::Empty) => break,
                    Err(TokioTryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.data_rx = None;
            self.running = false;
        }

        while let Ok(message) = self.rx.try_recv() {
            self.handle_message(message);
        }

        if self.refresh_after_apply {
            self.refresh_after_apply = false;
            self.start_introspection(ctx);
            self.status = "Cambios aplicados. Actualizando el esquema…".to_string();
        }

        if self.data_rx.is_some() {
            // Hay más lotes pendientes: no se espera a la siguiente entrada.
            ctx.request_repaint_after(Duration::from_millis(10));
        } else if self.running || self.left.busy || self.right.busy {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn window_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(
                RichText::new("Comparación de bases de datos")
                    .strong()
                    .size(16.0),
            );
            ui.separator();
            ui.label(
                RichText::new(
                    "Conexiones de lectura - los cambios se aplican solo con confirmación",
                )
                .weak()
                .size(10.5),
            );
            if self.running {
                ui.spinner();
                if ui.button("Cancelar").clicked() {
                    self.cancel_all();
                }
            }
        });
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, DbTab::Connections, "Conexiones");
            let schema_label = if self
                .left
                .tables
                .iter()
                .any(|row| row.status != TableStatus::Same)
            {
                "Esquema *"
            } else {
                "Esquema"
            };
            ui.selectable_value(&mut self.tab, DbTab::Schema, schema_label);
            let data_label = if self.grid.total() > 0 {
                format!("Datos ({})", self.grid.total())
            } else {
                "Datos".to_string()
            };
            ui.selectable_value(&mut self.tab, DbTab::Data, data_label);
        });
        ui.separator();
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.label(RichText::new(&self.status).weak().size(10.5));
        ui.add_space(2.0);
        match self.tab {
            DbTab::Connections => self.connections_tab(ui),
            DbTab::Schema => self.schema_tab(ui),
            DbTab::Data => self.data_tab(ui),
        }
    }

    // ─────────────────────────── Conexiones ───────────────────────────

    fn connections_tab(&mut self, ui: &mut Ui) {
        ui.label(
            RichText::new(
                "Configura un perfil por lado. Las contraseñas viajan al llavero del sistema, no al archivo de perfiles.",
            )
            .weak()
            .size(11.0),
        );
        ui.add_space(6.0);
        ui.columns(2, |columns| {
            self.side_panel(&mut columns[0], Side::Left);
            self.side_panel(&mut columns[1], Side::Right);
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = !self.running && self.left.form.is_ready() && self.right.form.is_ready();
            if ui
                .add_enabled(ready, egui::Button::new("Conectar y comparar esquema"))
                .on_hover_text("Abre las dos conexiones en paralelo e introspecciona el esquema.")
                .clicked()
            {
                self.start_introspection(ui.ctx());
            }
            if ui
                .add_enabled(!self.running, egui::Button::new("Cambiar lados"))
                .clicked()
            {
                self.cancel_all();
                std::mem::swap(&mut self.left, &mut self.right);
                self.schema = None;
                self.grid.clear(None);
                self.selected_table = None;
                self.status = "Lados intercambiados. Vuelve a comparar los esquemas.".to_string();
            }
        });
    }

    fn side_panel(&mut self, ui: &mut Ui, side: Side) {
        let profiles = self.profiles.clone();
        let ctx = ui.ctx().clone();
        let mut action = None;
        let mut pending_form = None;
        let mut connection_changed = false;
        {
            let state = self.side_mut(side);
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(side.label()).strong());
                    if state.busy {
                        ui.spinner();
                    }
                });
                let selected_text = if state.form.name.trim().is_empty() {
                    "Personalizado".to_string()
                } else {
                    state.form.name.clone()
                };
                egui::ComboBox::from_id_salt(format!("db-profile-{side:?}"))
                    .selected_text(selected_text)
                    .width((ui.available_width() - 8.0).max(120.0))
                    .show_ui(ui, |ui| {
                        for (index, profile) in profiles.iter().enumerate() {
                            let label = format!("{} - {}", profile.name, profile.engine.name());
                            if ui
                                .selectable_label(state.profile_index == Some(index), label)
                                .clicked()
                            {
                                pending_form = Some(ConnectionForm::from_profile(profile));
                                state.profile_index = Some(index);
                            }
                        }
                        if ui
                            .selectable_label(state.profile_index.is_none(), "Personalizado")
                            .clicked()
                        {
                            state.profile_index = None;
                        }
                    });
                if let Some(form) = pending_form.take() {
                    state.reset_connection();
                    state.form = form;
                    state.schema =
                        default_schema(state.form.engine, &state.schemas, &state.form.database);
                    connection_changed = true;
                }
                ui.label(RichText::new(state.form.summary()).size(11.0).weak());
                if !state.schemas.is_empty() {
                    let previous_schema = state.schema.clone();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Esquema").size(11.0));
                        egui::ComboBox::from_id_salt(format!("db-schema-{side:?}"))
                            .selected_text(if state.schema.is_empty() {
                                "(automático)"
                            } else {
                                state.schema.as_str()
                            })
                            .show_ui(ui, |ui| {
                                for schema in &state.schemas {
                                    ui.selectable_value(&mut state.schema, schema.clone(), schema);
                                }
                            });
                    });
                    if state.schema != previous_schema {
                        state.meta = None;
                        state.tables.clear();
                        connection_changed = true;
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Editar…").clicked() {
                        action = Some(SideAction::Edit);
                    }
                    if ui
                        .add_enabled(
                            !state.busy && state.form.is_ready(),
                            egui::Button::new("Probar"),
                        )
                        .clicked()
                    {
                        action = Some(SideAction::Test);
                    }
                    if ui
                        .add_enabled(
                            !state.busy && state.form.is_ready(),
                            egui::Button::new("Guardar"),
                        )
                        .clicked()
                    {
                        action = Some(SideAction::Save);
                    }
                });
                if let Some(error) = &state.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if !state.status.is_empty() {
                    ui.label(RichText::new(&state.status).weak().size(10.5));
                }
            });
        }

        if connection_changed {
            self.cancel_all();
            self.schema = None;
            self.selected_table = None;
            self.grid.clear(None);
            self.status = "Perfil cambiado. Vuelve a conectar.".to_string();
        }

        match action {
            Some(SideAction::Edit) => {
                let form = self.side_ref(side).form.clone();
                self.modal = Some(ConnModal::new(side, form));
            }
            Some(SideAction::Test) => {
                let form = self.side_ref(side).form.clone();
                match form.to_profile() {
                    Ok(profile) => self.start_test(side, profile, &ctx),
                    Err(error) => self.side_mut(side).error = Some(error),
                }
            }
            Some(SideAction::Save) => {
                let form = self.side_ref(side).form.clone();
                match form.to_profile() {
                    Ok(profile) => {
                        let index = self.save_profile(profile.clone(), true, &ctx);
                        let state = self.side_mut(side);
                        state.profile_index = Some(index);
                        state.form = ConnectionForm::from_profile(&profile);
                        state.status = "Perfil guardado.".to_string();
                        state.error = None;
                    }
                    Err(error) => self.side_mut(side).error = Some(error),
                }
            }
            None => {}
        }
    }

    fn start_test(&mut self, side: Side, profile: DbProfile, ctx: &egui::Context) {
        if let Some(modal) = self.modal.as_mut() {
            if modal.target == ConnTarget::Side(side) {
                modal.testing = true;
                modal.test_result = None;
            }
        }
        let cancel = CancellationToken::new();
        let task = self.next_task();
        {
            let state = self.side_mut(side);
            if let Some(previous) = state.cancel.replace(cancel.clone()) {
                previous.cancel();
            }
            state.test_task = task;
            state.busy = true;
            state.error = None;
            state.status = "Probando la conexión…".to_string();
        }
        self.status = format!("{}: probando la conexión…", side.label());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.side_mut(side).busy = false;
            return;
        };
        runtime.spawn(async move {
            let result = test_connection(profile, cancel)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::Tested { side, task, result });
            ctx.request_repaint();
        });
    }

    fn start_introspection(&mut self, ctx: &egui::Context) {
        let left_profile = match self.left.form.to_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.left.error = Some(error);
                self.tab = DbTab::Connections;
                return;
            }
        };
        let right_profile = match self.right.form.to_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.right.error = Some(error);
                self.tab = DbTab::Connections;
                return;
            }
        };
        self.cancel_all();
        let left_introspector = self.left.introspector.clone();
        let right_introspector = self.right.introspector.clone();
        let reusing = left_introspector.is_some() && right_introspector.is_some();
        self.left.meta = None;
        self.right.meta = None;
        self.left.tables.clear();
        self.right.tables.clear();
        self.schema = None;
        self.grid.clear(None);
        self.selected_table = None;
        self.running = true;
        self.left.busy = true;
        self.right.busy = true;
        self.error = None;
        self.status = if reusing {
            "Comparando esquemas con las conexiones existentes…".to_string()
        } else {
            "Conectando con las dos bases de datos…".to_string()
        };
        let cancel = CancellationToken::new();
        let task = self.next_task();
        self.introspection_task = Some(task);
        self.cancel = Some(cancel.clone());
        let left_schema = self.left.schema.clone();
        let right_schema = self.right.schema.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            self.left.busy = false;
            self.right.busy = false;
            return;
        };
        runtime.spawn(async move {
            let result = introspect_both(
                left_profile,
                right_profile,
                left_introspector,
                right_introspector,
                left_schema,
                right_schema,
                cancel,
            )
            .await
            .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::Introspected {
                task,
                result: Box::new(result),
            });
            ctx.request_repaint();
        });
    }

    // ─────────────────────────── Esquema ───────────────────────────

    fn schema_tab(&mut self, ui: &mut Ui) {
        if self.schema.is_none() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label("Conecta ambos lados para comparar sus esquemas.");
            });
            return;
        }
        let height = (ui.available_height() - 8.0).max(160.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(270.0, height),
                Layout::top_down(Align::LEFT),
                |ui| self.tables_panel(ui),
            );
            ui.separator();
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Aplicar cambios:").strong());
                    let can_lr =
                        !self.running && self.selected_can_apply() && self.right.form.is_ready();
                    let can_rl =
                        !self.running && self.selected_can_apply() && self.left.form.is_ready();
                    if ui
                        .add_enabled(can_lr, egui::Button::new("Izquierda -> Derecha"))
                        .on_hover_text(
                            "Aplica los cambios estructurales de la izquierda en la derecha.",
                        )
                        .clicked()
                    {
                        self.prepare_apply(SyncDirection::LeftToRight);
                    }
                    if ui
                        .add_enabled(can_rl, egui::Button::new("Derecha -> Izquierda"))
                        .on_hover_text(
                            "Aplica los cambios estructurales de la derecha en la izquierda.",
                        )
                        .clicked()
                    {
                        self.prepare_apply(SyncDirection::RightToLeft);
                    }
                });
                if let Some(name) = self.selected_table.as_deref() {
                    ui.label(RichText::new(format!("DDL de {name}")).strong());
                    ui.add_space(2.0);
                }
                let left_label = self.side_definition_label(Side::Left);
                let right_label = self.side_definition_label(Side::Right);
                let accent = ui.visuals().selection.bg_fill;
                egui::Frame::none()
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(egui::Stroke::new(1.0_f32, accent))
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        ui.columns(2, |columns| {
                            columns[0].vertical(|ui| {
                                ui.label(
                                    RichText::new("IZQUIERDA").strong().size(10.5).color(accent),
                                );
                                ui.label(RichText::new(&left_label).size(12.0));
                            });
                            columns[1].vertical(|ui| {
                                ui.label(
                                    RichText::new("DERECHA").strong().size(10.5).color(accent),
                                );
                                ui.label(RichText::new(&right_label).size(12.0));
                            });
                        });
                    });
                ui.add_space(4.0);
                if let Some(schema) = self.schema.as_mut() {
                    schema.show(ui);
                    self.schema_mode = schema.mode();
                }
            });
        });
    }

    fn tables_panel(&mut self, ui: &mut Ui) {
        ui.add(
            egui::TextEdit::singleline(&mut self.table_search)
                .desired_width(230.0)
                .hint_text("Buscar tabla…"),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Generar DDL completo").clicked() {
                self.generate_script(false);
            }
            if ui
                .add_enabled(!self.running, egui::Button::new("Recargar"))
                .on_hover_text(
                    "Vuelve a introspeccionar ambos esquemas con la configuración actual.",
                )
                .clicked()
            {
                self.start_introspection(ui.ctx());
            }
        });
        ui.add_space(2.0);
        let needle = self.table_search.trim().to_lowercase();
        let mut selected = self.selected_table.clone();
        #[cfg(test)]
        let mut row_rects = Vec::new();
        {
            let visible_rows = self
                .left
                .tables
                .iter()
                .filter(|row| needle.is_empty() || row.name.to_lowercase().contains(&needle))
                .collect::<Vec<_>>();
            egui::ScrollArea::vertical()
                .id_salt("db-table-list")
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .max_height((ui.available_height() - 8.0).max(80.0))
                .show_rows(ui, 22.0, visible_rows.len(), |ui, range| {
                    for index in range {
                        let Some(row) = visible_rows.get(index) else {
                            continue;
                        };
                        let selected_row = selected.as_deref() == Some(row.name.as_str());
                        let width = (ui.available_width() - 2.0).max(80.0);
                        let (rect, response) =
                            ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
                        #[cfg(test)]
                        row_rects.push((row.name.clone(), rect));
                        if ui.is_rect_visible(rect) {
                            let visuals = ui.style().interact_selectable(&response, selected_row);
                            if selected_row || response.hovered() || response.has_focus() {
                                ui.painter().rect(
                                    rect,
                                    visuals.rounding,
                                    visuals.weak_bg_fill,
                                    visuals.bg_stroke,
                                );
                            }
                            let color = status_color(ui, row.status);
                            let icon_rect = egui::Rect::from_center_size(
                                rect.left_center() + egui::vec2(13.0, 0.0),
                                egui::vec2(13.0, 13.0),
                            );
                            paint_icon(ui.painter(), icon_rect, row.status.icon(), color);
                            ui.painter().with_clip_rect(rect).text(
                                rect.left_center() + egui::vec2(25.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                &row.name,
                                egui::FontId::proportional(12.0),
                                color,
                            );
                        }
                        let response = response
                            .on_hover_text(format!(
                                "{} | {} | {} columnas | {}",
                                row.name,
                                row.kind_label(),
                                row.columns,
                                row.status.label()
                            ))
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        let pointer_pressed =
                            response.hovered() && ui.input(|input| input.pointer.primary_pressed());
                        let keyboard_activated = response.has_focus()
                            && ui.input(|input| {
                                input.key_pressed(egui::Key::Enter)
                                    || input.key_pressed(egui::Key::Space)
                            });
                        if response.clicked()
                            || response.double_clicked()
                            || pointer_pressed
                            || keyboard_activated
                        {
                            selected = Some(row.name.clone());
                        }
                    }
                });
        }
        #[cfg(test)]
        {
            self.row_rects = row_rects;
        }
        if self.selected_table != selected {
            self.cancel_data();
            self.grid.clear(None);
            self.selected_table = selected;
            self.load_schema_view();
        } else {
            self.selected_table = selected;
        }
    }

    /// Carga en el visor únicamente el DDL de la tabla seleccionada.
    fn load_schema_view(&mut self) {
        let Some(name) = self.selected_table.clone() else {
            self.schema = None;
            return;
        };
        let (Some(left), Some(right)) = (self.left.meta.as_ref(), self.right.meta.as_ref()) else {
            self.schema = None;
            return;
        };
        let left_table = left.tables.get(&name);
        let right_table = right.tables.get(&name);
        if left_table.is_none() && right_table.is_none() {
            self.schema = None;
            return;
        }
        let left_ddl = left_table
            .map(|table| table.canonical_ddl())
            .unwrap_or_else(|| format!("-- La tabla '{name}' no existe en el lado izquierdo."));
        let right_ddl = right_table
            .map(|table| table.canonical_ddl())
            .unwrap_or_else(|| format!("-- La tabla '{name}' no existe en el lado derecho."));
        let changes = match (left_table, right_table) {
            (Some(_), Some(_)) => {
                if left_ddl == right_ddl {
                    Vec::new()
                } else {
                    vec![TableChange::Modified {
                        table: name.clone(),
                        left_ddl: left_ddl.clone(),
                        right_ddl: right_ddl.clone(),
                    }]
                }
            }
            (Some(_), None) => vec![TableChange::OnlyLeft {
                table: name.clone(),
                ddl: left_ddl.clone(),
            }],
            (None, Some(_)) => vec![TableChange::OnlyRight {
                table: name.clone(),
                ddl: right_ddl.clone(),
            }],
            (None, None) => Vec::new(),
        };
        let result = SchemaDiffResult {
            left_ddl,
            right_ddl,
            changes,
        };
        self.schema = Some(SchemaViewState::new(&result, self.schema_mode));
    }

    fn selected_can_apply(&self) -> bool {
        let Some(name) = self.selected_table.as_deref() else {
            return false;
        };
        let Some(row) = self.left.tables.iter().find(|row| row.name == name) else {
            return false;
        };
        row.kind == TableKind::Table
            && row.status != TableStatus::Same
            && self.left.meta.is_some()
            && self.right.meta.is_some()
    }

    fn prepare_apply(&mut self, direction: SyncDirection) {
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

    fn apply_window(&mut self, ctx: &egui::Context) {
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

    fn cancel_data(&mut self) {
        if self.data_task.take().is_some() {
            if let Some(cancel) = self.cancel.take() {
                cancel.cancel();
            }
            self.data_rx = None;
            self.running = false;
        }
    }

    fn generate_script(&mut self, include_dml: bool) {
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

    // ─────────────────────────── Datos ───────────────────────────

    fn data_tab(&mut self, ui: &mut Ui) {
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

    fn start_data_diff(&mut self, ctx: &egui::Context) {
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

    // ─────────────────────────── Mensajes ───────────────────────────

    fn handle_message(&mut self, message: UiMsg) {
        match message {
            UiMsg::Tested { side, task, result } => {
                if self.side_ref(side).test_task != task {
                    return;
                }
                let state = self.side_mut(side);
                state.busy = false;
                state.cancel = None;
                state.test_task = 0;
                if let Some(modal) = self.modal.as_mut() {
                    if modal.target == ConnTarget::Side(side) {
                        modal.testing = false;
                        modal.test_result = Some(match &result {
                            Ok(schemas) => Ok(format!("{} esquema(s) disponibles.", schemas.len())),
                            Err(error) => Err(error.clone()),
                        });
                    }
                }
                match result {
                    Ok(schemas) => {
                        let state = self.side_mut(side);
                        state.schemas = schemas;
                        if state.schema.is_empty() {
                            state.schema = default_schema(
                                state.form.engine,
                                &state.schemas,
                                &state.form.database,
                            );
                        }
                        state.error = None;
                        state.status =
                            format!("Conexión correcta - {} esquema(s)", state.schemas.len());
                        self.status = format!("{}: conexión correcta.", side.label());
                        self.error = None;
                    }
                    Err(error) => {
                        let state = self.side_mut(side);
                        state.status.clear();
                        state.error = Some(error.clone());
                        self.status = format!("{}: {error}", side.label());
                    }
                }
            }
            UiMsg::Introspected { task, result } => {
                if self.introspection_task != Some(task) {
                    return;
                }
                self.introspection_task = None;
                self.running = false;
                self.left.busy = false;
                self.right.busy = false;
                match *result {
                    Ok(introspection) => {
                        self.left.introspector = Some(introspection.left_introspector);
                        self.right.introspector = Some(introspection.right_introspector);
                        self.left.schemas = introspection.left_schemas;
                        self.right.schemas = introspection.right_schemas;
                        self.left.schema = introspection.left_schema;
                        self.right.schema = introspection.right_schema;
                        self.left.meta = Some(introspection.left_meta.clone());
                        self.right.meta = Some(introspection.right_meta.clone());
                        self.left.tables = build_tables(
                            &introspection.left_meta,
                            &introspection.right_meta,
                            &introspection.result,
                        );
                        self.right.tables = self.left.tables.clone();
                        self.selected_table = preferred_table(
                            &self.left.tables,
                            &introspection.left_meta,
                            &introspection.right_meta,
                        );
                        self.load_schema_view();
                        self.grid.clear(None);
                        self.tab = DbTab::Schema;
                        let differences = self
                            .left
                            .tables
                            .iter()
                            .filter(|row| row.status != TableStatus::Same)
                            .count();
                        self.status = if differences == 0 {
                            "Esquema comparado. No hay diferencias.".to_string()
                        } else {
                            format!("Esquema comparado. {differences} tabla(s) con diferencias.")
                        };
                        self.error = None;
                        self.left.status = "Esquema introspeccionado.".to_string();
                        self.right.status = "Esquema introspeccionado.".to_string();
                    }
                    Err(error) => {
                        self.left.introspector = None;
                        self.right.introspector = None;
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::DataFinished { task, result } => {
                if self.data_task != Some(task) {
                    return;
                }
                self.data_task = None;
                self.running = false;
                match result {
                    Ok(stats) => {
                        self.grid.finish(stats);
                        self.error = None;
                        self.status = format!(
                            "Comparación de datos completada: {} diferencia(s).",
                            self.grid.total()
                        );
                    }
                    Err(error) => {
                        self.grid.finished = true;
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::Applied { task, result } => {
                if self.apply_task != Some(task) {
                    return;
                }
                self.apply_task = None;
                self.running = false;
                match result {
                    Ok(()) => {
                        self.error = None;
                        self.status = "Cambios aplicados. Actualizando el esquema…".to_string();
                        self.refresh_after_apply = true;
                    }
                    Err(error) => {
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::DryRunFinished { task, result } => {
                if let Some(prompt) = self.apply_prompt.as_mut() {
                    if prompt.dry_task == Some(task) {
                        prompt.dry_task = None;
                        prompt.dry_result = Some(result);
                    }
                }
                self.running = false;
                self.cancel = None;
            }
            UiMsg::ManagerTested { task, result } => {
                if self.manager_test_task != Some(task) {
                    return;
                }
                self.manager_test_task = None;
                self.manager_testing = false;
                self.running = false;
                self.cancel = None;
                let message = match &result {
                    Ok(schemas) => Ok(format!("{} esquema(s) disponibles.", schemas.len())),
                    Err(error) => Err(error.clone()),
                };
                let selected_id = self
                    .manager_selected
                    .and_then(|index| self.profiles.get(index))
                    .map(|profile| profile.id.clone());
                if selected_id.is_some() && selected_id == self.manager_test_profile {
                    self.manager_test_result = Some(message.clone());
                } else {
                    self.manager_test_result = None;
                }
                self.manager_test_profile = None;
                if let Some(modal) = self.modal.as_mut() {
                    if modal.target == ConnTarget::Manager {
                        modal.testing = false;
                        modal.test_result = Some(message.clone());
                    }
                }
                match result {
                    Ok(schemas) => {
                        self.error = None;
                        self.status = format!("Conexión correcta · {} esquema(s).", schemas.len());
                    }
                    Err(error) => {
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::Saved(result) => match result {
                Ok(path) => {
                    if let Some(script) = self.script.as_mut() {
                        script.saved = Some(format!("Guardado en {}", path.display()));
                    }
                    self.status = format!("Script guardado en {}.", path.display());
                }
                Err(error) => {
                    self.error = Some(error.clone());
                    self.status = error;
                }
            },
            UiMsg::ProfilesSaved(result) => match result {
                Ok(()) => self.status = "Perfiles guardados.".to_string(),
                Err(error) => {
                    self.error = Some(error.clone());
                    self.status = error;
                }
            },
        }
    }

    // ─────────────────────────── Diálogos ───────────────────────────

    fn modal_window_for(&mut self, ctx: &egui::Context, manager: bool) {
        let target = match self.modal.as_ref() {
            Some(modal) => modal.target,
            None => return,
        };
        if (target == ConnTarget::Manager) != manager {
            return;
        }
        let action = match self.modal.as_mut() {
            Some(modal) => modal.show(ctx),
            None => return,
        };
        match action {
            ConnAction::None => {}
            ConnAction::Cancel => self.modal = None,
            ConnAction::Test(profile) => {
                if let Some(modal) = self.modal.as_mut() {
                    modal.testing = true;
                    modal.test_result = None;
                }
                match target {
                    ConnTarget::Side(side) => self.start_test(side, profile, ctx),
                    ConnTarget::Manager => self.start_manager_test(profile, ctx),
                }
            }
            ConnAction::Save(profile, remember) => match target {
                ConnTarget::Side(side) => {
                    let index = self.save_profile(profile.clone(), remember, ctx);
                    self.cancel_all();
                    self.schema = None;
                    self.selected_table = None;
                    self.grid.clear(None);
                    let state = self.side_mut(side);
                    state.cancel_test();
                    state.introspector = None;
                    state.meta = None;
                    state.tables.clear();
                    state.schemas.clear();
                    state.schema.clear();
                    state.form = ConnectionForm::from_profile(&profile);
                    state.profile_index = Some(index);
                    state.error = None;
                    self.status = "Perfil actualizado. Vuelve a conectar.".to_string();
                    if let Some(modal) = self.modal.as_mut() {
                        modal.form = ConnectionForm::from_profile(&profile);
                        modal.test_result = Some(Ok(if remember {
                            "Perfil guardado.".to_string()
                        } else {
                            "Perfil aplicado solo en memoria.".to_string()
                        }));
                    }
                }
                ConnTarget::Manager => {
                    self.save_manager_profile(profile, remember, ctx, false);
                }
            },
            ConnAction::Accept(profile, remember) => match target {
                ConnTarget::Side(side) => {
                    let index = if remember {
                        Some(self.save_profile(profile.clone(), true, ctx))
                    } else {
                        None
                    };
                    self.cancel_all();
                    self.schema = None;
                    self.selected_table = None;
                    self.grid.clear(None);
                    let state = self.side_mut(side);
                    state.cancel_test();
                    state.introspector = None;
                    state.meta = None;
                    state.tables.clear();
                    state.schemas.clear();
                    state.schema.clear();
                    state.form = ConnectionForm::from_profile(&profile);
                    state.profile_index = index;
                    state.error = None;
                    state.status =
                        "Perfil aplicado. Pulsa «Conectar y comparar esquema».".to_string();
                    self.modal = None;
                    self.tab = DbTab::Connections;
                }
                ConnTarget::Manager => {
                    self.save_manager_profile(profile, remember, ctx, true);
                }
            },
        }
    }

    fn save_manager_profile(
        &mut self,
        profile: DbProfile,
        remember: bool,
        ctx: &egui::Context,
        close_modal: bool,
    ) {
        let index = self.save_profile(profile.clone(), remember, ctx);
        self.manager_selected = Some(index);
        self.manager_test_result = None;
        self.manager_testing = false;
        self.manager_test_task = None;
        self.status = if remember {
            "Perfil guardado.".to_string()
        } else {
            "Perfil actualizado solo en memoria.".to_string()
        };
        if close_modal {
            self.modal = None;
        } else if let Some(modal) = self.modal.as_mut() {
            modal.form = ConnectionForm::from_profile(&profile);
            modal.test_result = Some(Ok(if remember {
                "Perfil guardado.".to_string()
            } else {
                "Perfil aplicado solo en memoria.".to_string()
            }));
        }
    }

    fn start_manager_test(&mut self, profile: DbProfile, ctx: &egui::Context) {
        let task = self.next_task();
        self.manager_testing = true;
        self.manager_test_result = None;
        self.manager_test_profile = Some(profile.id.clone());
        self.manager_test_task = Some(task);
        self.running = true;
        self.error = None;
        self.status = format!("Probando conexión '{}'…", profile.name);
        if let Some(modal) = self.modal.as_mut() {
            if modal.target == ConnTarget::Manager {
                modal.testing = true;
                modal.test_result = None;
            }
        }
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            self.manager_testing = false;
            self.manager_test_task = None;
            return;
        };
        runtime.spawn(async move {
            let result = test_connection(profile, cancel)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::ManagerTested { task, result });
            ctx.request_repaint();
        });
    }

    fn use_manager_profile(&mut self, side: Side) {
        let Some(index) = self.manager_selected else {
            return;
        };
        let Some(profile) = self.profiles.get(index).cloned() else {
            return;
        };
        let state = self.side_mut(side);
        state.cancel_test();
        state.reset_connection();
        state.form = ConnectionForm::from_profile(&profile);
        state.profile_index = Some(index);
        state.status = "Perfil cargado desde el administrador.".to_string();
        if self
            .modal
            .as_ref()
            .is_some_and(|modal| modal.target == ConnTarget::Manager)
        {
            self.modal = None;
        }
        self.manager_open = false;
        self.open_requested = true;
        self.tab = DbTab::Connections;
        self.status = format!("Perfil '{}' cargado en {}.", profile.name, side.label());
    }

    fn delete_manager_profile(&mut self, index: usize, ctx: &egui::Context) {
        if index >= self.profiles.len() {
            return;
        }
        let profile = self.profiles.remove(index);
        self.manager_delete = None;
        self.manager_test_result = None;
        self.manager_testing = false;
        self.manager_test_task = None;
        self.manager_selected = if self.profiles.is_empty() {
            None
        } else {
            Some(index.min(self.profiles.len() - 1))
        };
        for side in [&mut self.left, &mut self.right] {
            side.profile_index = match side.profile_index {
                Some(current) if current == index => None,
                Some(current) if current > index => Some(current - 1),
                other => other,
            };
            if side.form.profile_id == profile.id {
                side.profile_index = None;
            }
        }
        if self
            .modal
            .as_ref()
            .is_some_and(|modal| modal.form.profile_id == profile.id)
        {
            self.modal = None;
        }
        let profiles = self.profiles.clone();
        let id = profile.id.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = profile::save_profiles(&profiles)
                .and_then(|_| profile::delete_all_secrets(&id))
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::ProfilesSaved(result));
            ctx.request_repaint();
        });
        self.status = format!("Perfil '{}' eliminado.", profile.name);
    }

    fn profile_detail_rows(profile: &DbProfile) -> Vec<(&'static str, String)> {
        let mut rows = vec![
            ("Nombre", profile.name.clone()),
            ("Motor", profile.engine.name().to_string()),
        ];
        match profile.engine {
            DbEngine::Sqlite => {
                rows.push(("Archivo", profile.path.clone().unwrap_or_default()));
            }
            DbEngine::Postgres | DbEngine::MySql => {
                rows.push(("Host", profile.host.clone()));
                rows.push(("Puerto", profile.port.to_string()));
                rows.push(("Base de datos", profile.database.clone()));
                rows.push(("Usuario", profile.user.clone()));
                rows.push((
                    "SSL/TLS",
                    profile
                        .ssl_mode
                        .clone()
                        .unwrap_or_else(|| "predeterminado".to_string()),
                ));
            }
        }
        rows.push(("Timeout", format!("{} s", profile.connect_timeout_secs)));
        if let Some(ssh) = profile.ssh_tunnel.as_ref() {
            let auth = match ssh.auth {
                SshAuth::Password => "contraseña",
                SshAuth::Key => "clave privada",
                SshAuth::Agent => "agente",
            };
            rows.push((
                "Túnel SSH",
                format!("{}@{}:{} ({auth})", ssh.user, ssh.host, ssh.port),
            ));
        }
        rows
    }

    fn script_window(&mut self, ctx: &egui::Context) {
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

    // ─────────────────────────── Utilidades ───────────────────────────

    fn side_mut(&mut self, side: Side) -> &mut SideState {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    fn side_ref(&self, side: Side) -> &SideState {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    fn side_definition_label(&self, side: Side) -> String {
        let state = self.side_ref(side);
        let profile = if state.form.name.trim().is_empty() {
            state.form.summary()
        } else {
            format!("{} | {}", state.form.name.trim(), state.form.summary())
        };
        let schema = if state.schema.trim().is_empty() {
            state.form.database.trim()
        } else {
            state.schema.trim()
        };
        let table = self.selected_table.as_deref().unwrap_or("");
        if schema.is_empty() {
            format!("{profile} | {table}")
        } else {
            format!("{profile} | {schema}.{table}")
        }
    }

    fn next_task(&mut self) -> u64 {
        self.task_seq = self.task_seq.wrapping_add(1);
        self.task_seq
    }

    fn ensure_runtime(&mut self) -> Option<&Runtime> {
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

    fn cancel_all(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        for state in [&mut self.left, &mut self.right] {
            if let Some(cancel) = state.cancel.take() {
                cancel.cancel();
            }
            state.busy = false;
            state.test_task = 0;
        }
        self.running = false;
        self.data_rx = None;
        self.introspection_task = None;
        self.data_task = None;
        self.apply_task = None;
        self.refresh_after_apply = false;
        self.apply_prompt = None;
        self.manager_test_task = None;
        self.manager_testing = false;
        self.manager_test_profile = None;
        if let Some(modal) = self.modal.as_mut() {
            modal.testing = false;
        }
        self.status = "Operación cancelada.".to_string();
    }

    fn save_profile(&mut self, profile: DbProfile, persist: bool, ctx: &egui::Context) -> usize {
        let index = match self.profiles.iter().position(|item| item.id == profile.id) {
            Some(index) => {
                self.profiles[index] = profile.clone();
                index
            }
            None => {
                self.profiles.push(profile.clone());
                self.profiles.len() - 1
            }
        };
        if persist {
            let profiles = self.profiles.clone();
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result =
                    persist_profile(&profiles, &profile).map_err(|error| error.to_string());
                let _ = tx.send(UiMsg::ProfilesSaved(result));
                ctx.request_repaint();
            });
        }
        index
    }
}

#[derive(Clone, Copy)]
enum SideAction {
    Edit,
    Test,
    Save,
}

fn status_color(ui: &Ui, status: TableStatus) -> egui::Color32 {
    let dark = ui.visuals().dark_mode;
    match status {
        TableStatus::Same => ui.visuals().text_color(),
        TableStatus::OnlyLeft => {
            if dark {
                egui::Color32::from_rgb(255, 130, 130)
            } else {
                egui::Color32::from_rgb(190, 40, 40)
            }
        }
        TableStatus::OnlyRight => {
            if dark {
                egui::Color32::from_rgb(110, 210, 150)
            } else {
                egui::Color32::from_rgb(20, 130, 70)
            }
        }
        TableStatus::Modified => {
            if dark {
                egui::Color32::from_rgb(235, 190, 90)
            } else {
                egui::Color32::from_rgb(150, 105, 10)
            }
        }
    }
}

fn table_meta(meta: &SchemaMeta, name: &str) -> SchemaMeta {
    let mut tables = BTreeMap::new();
    if let Some(table) = meta.tables.get(name) {
        tables.insert(name.to_string(), table.clone());
    }
    SchemaMeta {
        engine: meta.engine,
        schema: meta.schema.clone(),
        tables,
    }
}

fn build_tables(left: &SchemaMeta, right: &SchemaMeta, diff: &SchemaDiffResult) -> Vec<TableRow> {
    let modified = diff
        .changes
        .iter()
        .filter_map(|change| match change {
            TableChange::Modified { table, .. } => Some(table.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut rows = Vec::new();
    for (name, table) in &left.tables {
        let status = if right.tables.contains_key(name) {
            if modified.contains(name.as_str()) {
                TableStatus::Modified
            } else {
                TableStatus::Same
            }
        } else {
            TableStatus::OnlyLeft
        };
        rows.push(TableRow {
            name: name.clone(),
            kind: table.kind,
            status,
            columns: table.columns.len(),
        });
    }
    for (name, table) in &right.tables {
        if !left.tables.contains_key(name) {
            rows.push(TableRow {
                name: name.clone(),
                kind: table.kind,
                status: TableStatus::OnlyRight,
                columns: table.columns.len(),
            });
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

fn preferred_table(rows: &[TableRow], left: &SchemaMeta, right: &SchemaMeta) -> Option<String> {
    rows.iter()
        .find(|row| {
            row.kind == TableKind::Table
                && left.tables.contains_key(&row.name)
                && right.tables.contains_key(&row.name)
        })
        .or_else(|| rows.iter().find(|row| row.kind == TableKind::Table))
        .map(|row| row.name.clone())
}

fn default_schema(engine: DbEngine, schemas: &[String], database: &str) -> String {
    let preferred = match engine {
        DbEngine::Postgres => "public",
        DbEngine::MySql => database,
        DbEngine::Sqlite => "main",
    };
    if !preferred.is_empty() && schemas.iter().any(|schema| schema == preferred) {
        return preferred.to_string();
    }
    schemas.first().cloned().unwrap_or_default()
}

fn pick_schema(
    profile: &DbProfile,
    schemas: &[String],
    requested: &str,
) -> Result<String, DbError> {
    let requested = requested.trim();
    if !requested.is_empty() && schemas.iter().any(|schema| schema == requested) {
        return Ok(requested.to_string());
    }
    let fallback = default_schema(profile.engine, schemas, &profile.database);
    if fallback.is_empty() {
        Err(DbError::Connection(
            "la base de datos no expone ningún esquema visible".to_string(),
        ))
    } else {
        Ok(fallback)
    }
}

fn persist_profile(profiles: &[DbProfile], profile: &DbProfile) -> Result<(), DbError> {
    profile::save_profiles(profiles)?;
    if let Some(password) = &profile.password {
        profile::store_secret(&profile.id, SecretKind::DatabasePassword, password)?;
    }
    if let Some(password) = &profile.ssh_password {
        profile::store_secret(&profile.id, SecretKind::SshPassword, password)?;
    }
    if let Some(passphrase) = &profile.ssh_passphrase {
        profile::store_secret(&profile.id, SecretKind::SshPassphrase, passphrase)?;
    }
    Ok(())
}

async fn test_connection(
    profile: DbProfile,
    cancel: CancellationToken,
) -> Result<Vec<String>, DbError> {
    let introspector = DbIntrospector::connect(&profile, &cancel).await?;
    introspector.list_schemas().await
}

async fn introspect_both(
    left: DbProfile,
    right: DbProfile,
    left_introspector: Option<Arc<DbIntrospector>>,
    right_introspector: Option<Arc<DbIntrospector>>,
    left_schema: String,
    right_schema: String,
    cancel: CancellationToken,
) -> Result<Introspection, DbError> {
    let left_future = async {
        match left_introspector {
            Some(introspector) => Ok::<_, DbError>(introspector),
            None => DbIntrospector::connect(&left, &cancel).await.map(Arc::new),
        }
    };
    let right_future = async {
        match right_introspector {
            Some(introspector) => Ok::<_, DbError>(introspector),
            None => DbIntrospector::connect(&right, &cancel).await.map(Arc::new),
        }
    };
    let (left_introspector, right_introspector) = tokio::try_join!(left_future, right_future)?;
    let (left_schemas, right_schemas) = tokio::try_join!(
        left_introspector.list_schemas(),
        right_introspector.list_schemas()
    )?;
    let left_schema = pick_schema(&left, &left_schemas, &left_schema)?;
    let right_schema = pick_schema(&right, &right_schemas, &right_schema)?;
    let (left_meta, right_meta) = tokio::try_join!(
        left_introspector.introspect_schema(&left_schema, &cancel),
        right_introspector.introspect_schema(&right_schema, &cancel)
    )?;
    let result = diff_schemas(&left_meta, &right_meta);
    Ok(Introspection {
        left_introspector,
        right_introspector,
        left_schemas,
        right_schemas,
        left_meta,
        right_meta,
        result,
        left_schema,
        right_schema,
    })
}

async fn dry_run_ddl(
    target: DbProfile,
    script: String,
    cancel: CancellationToken,
) -> Result<String, DbError> {
    let pool = DbPool::connect_write(&target, &cancel).await?;
    pool.execute_dry_run(&script).await?;
    drop(pool);
    Ok("Dry run correcto: los cambios se revirtieron y no se guardó nada.".to_string())
}

async fn apply_ddl(
    target: DbProfile,
    script: String,
    cancel: CancellationToken,
) -> Result<(), DbError> {
    let pool = DbPool::connect_write(&target, &cancel).await?;
    pool.execute_raw(&script).await?;
    drop(pool);
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::model::{CanonicalType, Column, Index, Table};
    use sqlx::Row;
    use std::collections::BTreeMap;

    fn draw_main(state: &mut DbUiState, ctx: &egui::Context, open: &mut bool) {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.show_main(ui, open);
        });
        state.show_child_windows(ctx);
    }

    fn meta(names: &[&str]) -> SchemaMeta {
        let mut tables = BTreeMap::new();
        for name in names {
            tables.insert(
                (*name).to_string(),
                Table {
                    name: (*name).to_string(),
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
                    definition: None,
                },
            );
        }
        SchemaMeta {
            engine: DbEngine::Sqlite,
            schema: "main".to_string(),
            tables,
        }
    }

    #[test]
    fn construye_arbol_de_tablas_con_estados() {
        let left = meta(&["a", "b"]);
        let right = meta(&["b", "c"]);
        let diff = diff_schemas(&left, &right);
        let rows = build_tables(&left, &right, &diff);
        let status = |name: &str| {
            rows.iter()
                .find(|row| row.name == name)
                .map(|row| row.status)
        };
        assert_eq!(status("a"), Some(TableStatus::OnlyLeft));
        assert_eq!(status("b"), Some(TableStatus::Same));
        assert_eq!(status("c"), Some(TableStatus::OnlyRight));
    }

    #[test]
    fn esquema_por_defecto_por_motor() {
        assert_eq!(
            default_schema(DbEngine::Postgres, &["public".into(), "otro".into()], ""),
            "public"
        );
        assert_eq!(
            default_schema(DbEngine::Sqlite, &["main".into()], ""),
            "main"
        );
        assert_eq!(
            default_schema(DbEngine::MySql, &["ventas".into(), "otra".into()], "ventas"),
            "ventas"
        );
    }

    #[test]
    fn ventana_se_dibuja_sin_conexiones() {
        let mut state = DbUiState::with_profiles(Vec::new());
        let mut open = true;
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });
        assert!(open);
        assert!(!state.running);
    }

    fn sqlite_form(path: &std::path::Path) -> ConnectionForm {
        ConnectionForm {
            engine: DbEngine::Sqlite,
            path: path.display().to_string(),
            name: "prueba".to_string(),
            profile_id: format!("prueba-{}", path.display()),
            ..ConnectionForm::default()
        }
    }

    fn sqlite_file(dir: &std::path::Path, name: &str, sql: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime de prueba");
        runtime.block_on(async {
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true);
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .expect("crear SQLite");
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                .execute(&pool)
                .await
                .expect("esquema de prueba");
            pool.close().await;
        });
        path
    }

    #[test]
    fn aplicar_ddl_sqlite_de_izquierda_a_derecha() {
        let dir = std::env::temp_dir().join(format!(
            "mirror-mirror-db-apply-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("carpeta temporal");
        let left = sqlite_file(
            &dir,
            "left.sqlite",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);",
        );
        let right = sqlite_file(
            &dir,
            "right.sqlite",
            "CREATE TABLE users (id INTEGER PRIMARY KEY);",
        );

        let ctx = egui::Context::default();
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.form = sqlite_form(&left);
        state.right.form = sqlite_form(&right);
        state.start_introspection(&ctx);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            state.poll(&ctx);
            if !state.running && state.schema.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            state.schema.is_some(),
            "la introspección no terminó: {}",
            state.status
        );
        assert!(state.left.introspector.is_some());
        assert!(state.right.introspector.is_some());
        assert_eq!(state.selected_table.as_deref(), Some("users"));
        state.prepare_apply(SyncDirection::LeftToRight);
        let _ = ctx.run(Default::default(), |ctx| {
            state.show_child_windows(ctx);
        });
        let prompt = state.apply_prompt.take().expect("prompt de aplicación");
        assert!(
            prompt.script.contains("ALTER TABLE"),
            "el script no contiene el ALTER exacto: {}",
            prompt.script
        );
        assert!(
            prompt.script.contains("ADD COLUMN"),
            "el script no añade la columna: {}",
            prompt.script
        );
        assert!(
            !prompt.script.contains("CREATE TABLE"),
            "con ambas tablas existentes no debe recrear la tabla: {}",
            prompt.script
        );
        assert!(prompt.show_sql);
        assert!(prompt.target_label.contains("SQLite"));

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime de prueba");
        runtime.block_on(async {
            dry_run_ddl(
                prompt.target.clone(),
                prompt.script.clone(),
                CancellationToken::new(),
            )
            .await
            .expect("dry run en SQLite");

            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&right)
                .read_only(true)
                .create_if_missing(false);
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .expect("abrir destino tras dry run");
            let rows = sqlx::query("PRAGMA table_info(users)")
                .fetch_all(&pool)
                .await
                .expect("leer columnas tras dry run");
            let names = rows
                .iter()
                .filter_map(|row| row.try_get::<String, _>("name").ok())
                .collect::<Vec<_>>();
            assert!(
                !names.iter().any(|name| name == "name"),
                "el dry run no debería guardar la columna: {names:?}"
            );
            pool.close().await;
        });

        runtime.block_on(async {
            apply_ddl(prompt.target, prompt.script, CancellationToken::new())
                .await
                .expect("aplicar DDL en SQLite");
        });

        runtime.block_on(async {
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&right)
                .read_only(true)
                .create_if_missing(false);
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .expect("abrir destino");
            let rows = sqlx::query("PRAGMA table_info(users)")
                .fetch_all(&pool)
                .await
                .expect("leer columnas del destino");
            let names = rows
                .iter()
                .filter_map(|row| row.try_get::<String, _>("name").ok())
                .collect::<Vec<_>>();
            assert!(
                names.iter().any(|name| name == "name"),
                "la columna añadida no está en el destino: {names:?}"
            );
            pool.close().await;
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flujo_sqlite_completo_desde_la_ui() {
        let dir = std::env::temp_dir().join(format!(
            "mirror-mirror-db-ui-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("carpeta temporal");
        let left = sqlite_file(
            &dir,
            "left.sqlite",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
             INSERT INTO users VALUES (1, 'ana'), (2, 'luis'), (4, 'nuevo');",
        );
        let right = sqlite_file(
            &dir,
            "right.sqlite",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
             INSERT INTO users VALUES (1, 'ana'), (2, 'luis-mod'), (3, 'sobra');",
        );

        let ctx = egui::Context::default();
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.form = sqlite_form(&left);
        state.right.form = sqlite_form(&right);
        state.start_introspection(&ctx);

        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            state.poll(&ctx);
            if !state.running && state.schema.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            state.schema.is_some(),
            "la introspección no terminó: {}",
            state.status
        );
        assert!(state.left.introspector.is_some());
        assert!(state.right.introspector.is_some());
        assert_eq!(state.selected_table.as_deref(), Some("users"));
        let mut open = true;
        let _ = ctx.run(Default::default(), |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });
        assert!(open);

        state.start_data_diff(&ctx);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            state.poll(&ctx);
            if !state.running && state.grid.finished {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            state.grid.finished,
            "el data diff no terminó: {}",
            state.status
        );
        assert_eq!(state.grid.stats.identical_rows, 1);
        assert_eq!(state.grid.counts(), (1, 1, 1));
        let _ = ctx.run(Default::default(), |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });

        state.generate_script(true);
        let script = state.script.as_ref().expect("script generado");
        assert!(script.sql.contains("BEGIN;"));
        assert!(script.sql.contains("COMMIT;"));
        assert!(script.sql.contains("INSERT INTO"));
        assert!(script.sql.contains("UPDATE"));
        assert!(script.sql.contains("DELETE"));
        let _ = ctx.run(Default::default(), |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn administrador_de_conexiones_se_dibuja() {
        let mut profile = DbProfile::new("perfil-1", "Producción", DbEngine::Postgres);
        profile.host = "localhost".to_string();
        let mut state = DbUiState::with_profiles(vec![profile]);
        state.open_manager();
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            state.show_manager(ctx);
        });
        assert!(state.manager_open);
        assert_eq!(state.manager_selected, Some(0));

        state.open_new_connection();
        let _ = ctx.run(Default::default(), |ctx| {
            state.show_manager(ctx);
        });
        assert!(state
            .modal
            .as_ref()
            .is_some_and(|modal| modal.target == ConnTarget::Manager));

        state.manager_selected = Some(0);
        state.use_manager_profile(Side::Left);
        assert!(state.take_open_request());
        assert!(!state.manager_open);
        assert_eq!(state.left.form.engine, DbEngine::Postgres);
    }

    #[test]
    fn click_en_la_lista_dentro_de_la_vista_principal() {
        let left = meta(&["a", "b"]);
        let right = meta(&["a", "b"]);
        let diff = diff_schemas(&left, &right);
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.tables = build_tables(&left, &right, &diff);
        state.left.meta = Some(left);
        state.right.meta = Some(right);
        state.selected_table = Some("a".to_string());
        state.load_schema_view();
        state.tab = DbTab::Schema;

        let ctx = egui::Context::default();
        let mut open = true;
        let base = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = ctx.run(base(), |ctx| {
                draw_main(&mut state, ctx, &mut open);
            });
        }
        let position = state
            .row_rects
            .iter()
            .find(|(name, _)| name == "b")
            .map(|(_, rect)| rect.center())
            .expect("fila de la tabla b");
        let mut press = base();
        press.events.push(egui::Event::PointerMoved(position));
        press.events.push(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(press, |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });
        let mut release = base();
        release.events.push(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(release, |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });

        assert_eq!(state.selected_table.as_deref(), Some("b"));
        assert!(open);
    }

    #[test]
    fn click_en_la_lista_carga_el_ddl() {
        let left = meta(&["a", "b"]);
        let right = meta(&["a", "b"]);
        let diff = diff_schemas(&left, &right);
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.tables = build_tables(&left, &right, &diff);
        state.left.meta = Some(left);
        state.right.meta = Some(right);
        state.selected_table = Some("a".to_string());
        state.load_schema_view();

        let ctx = egui::Context::default();
        let base = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(320.0, 600.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(base(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.tables_panel(ui);
            });
        });
        let position = state
            .row_rects
            .iter()
            .find(|(name, _)| name == "b")
            .map(|(_, rect)| rect.center())
            .expect("fila de la tabla b");

        let mut press = base();
        press.events.push(egui::Event::PointerMoved(position));
        press.events.push(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(press, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.tables_panel(ui);
            });
        });

        let mut release = base();
        release.events.push(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(release, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.tables_panel(ui);
            });
        });

        assert_eq!(state.selected_table.as_deref(), Some("b"));
        assert!(state.schema.is_some());
    }

    #[test]
    fn la_lista_de_tablas_tiene_desplazamiento_vertical() {
        let names = (0..40)
            .map(|index| format!("tabla_{index:02}"))
            .collect::<Vec<_>>();
        let names_ref = names.iter().map(String::as_str).collect::<Vec<_>>();
        let left = meta(&names_ref);
        let right = meta(&names_ref);
        let diff = diff_schemas(&left, &right);
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.tables = build_tables(&left, &right, &diff);
        state.left.meta = Some(left);
        state.right.meta = Some(right);
        state.selected_table = Some(names[0].clone());
        state.load_schema_view();

        let ctx = egui::Context::default();
        let base = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(900.0, 600.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(base(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.schema_tab(ui);
            });
        });
        assert!(
            state.row_rects.iter().any(|(name, _)| name == &names[0]),
            "la primera tabla debería estar visible al inicio"
        );
        assert!(
            !state.row_rects.iter().any(|(name, _)| name == &names[30]),
            "la tabla 30 no debería estar visible al inicio"
        );

        let position = state
            .row_rects
            .iter()
            .find(|(name, _)| name == &names[0])
            .map(|(_, rect)| rect.center())
            .expect("primera tabla");
        for _ in 0..8 {
            let mut wheel = base();
            wheel.events.push(egui::Event::PointerMoved(position));
            wheel.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, -10.0),
                modifiers: egui::Modifiers::default(),
            });
            let _ = ctx.run(wheel, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    state.schema_tab(ui);
                });
            });
        }
        let _ = ctx.run(base(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.schema_tab(ui);
            });
        });

        assert!(
            state.row_rects.iter().any(|(name, _)| name == &names[30]),
            "la lista de tablas no se desplazó verticalmente"
        );
    }

    #[test]
    fn click_en_la_lista_dentro_del_panel_de_esquema() {
        let left = meta(&["a", "b"]);
        let right = meta(&["a", "b"]);
        let diff = diff_schemas(&left, &right);
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.tables = build_tables(&left, &right, &diff);
        state.left.meta = Some(left);
        state.right.meta = Some(right);
        state.selected_table = Some("a".to_string());
        state.load_schema_view();

        let ctx = egui::Context::default();
        let base = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(900.0, 600.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(base(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.schema_tab(ui);
            });
        });
        let position = state
            .row_rects
            .iter()
            .find(|(name, _)| name == "b")
            .map(|(_, rect)| rect.center())
            .expect("fila de la tabla b");

        let mut press = base();
        press.events.push(egui::Event::PointerMoved(position));
        press.events.push(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(press, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.schema_tab(ui);
            });
        });
        let mut release = base();
        release.events.push(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(release, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.schema_tab(ui);
            });
        });

        assert_eq!(state.selected_table.as_deref(), Some("b"));
    }

    #[test]
    fn carga_el_ddl_de_una_tabla_y_conserva_el_modo() {
        let mut state = DbUiState::with_profiles(Vec::new());
        state.left.meta = Some(meta(&["a", "b"]));
        state.right.meta = Some(meta(&["b", "c"]));
        state.schema_mode = SchemaMode::Unified;

        state.selected_table = Some("b".to_string());
        state.load_schema_view();
        let view = state.schema.as_ref().expect("vista de b");
        assert_eq!(view.mode(), SchemaMode::Unified);
        assert!(view.summary().contains("No hay diferencias"));

        state.selected_table = Some("a".to_string());
        state.load_schema_view();
        let view = state.schema.as_ref().expect("vista de a");
        assert_eq!(view.mode(), SchemaMode::Unified);
        assert!(view.summary().contains("solo a la izquierda"));

        state.selected_table = Some("c".to_string());
        state.load_schema_view();
        let view = state.schema.as_ref().expect("vista de c");
        assert_eq!(view.mode(), SchemaMode::Unified);
        assert!(view.summary().contains("solo a la derecha"));
    }

    #[test]
    fn cancelar_descarta_resultados_obsoletos() {
        let mut state = DbUiState::with_profiles(Vec::new());
        state.running = true;
        state.data_task = Some(7);
        state.cancel_all();
        assert!(!state.running);
        assert!(state.data_task.is_none());

        // Un resultado tardío de la tarea cancelada no debe reactivar la UI.
        state.handle_message(UiMsg::DataFinished {
            task: 7,
            result: Ok(DiffStats::default()),
        });
        assert!(!state.running);
        assert!(!state.grid.finished);
    }

    #[test]
    fn modal_de_conexion_se_dibuja() {
        let mut state = DbUiState::with_profiles(Vec::new());
        state.modal = Some(ConnModal::new(Side::Left, ConnectionForm::default()));
        let mut open = true;
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let _ = ctx.run(Default::default(), |ctx| {
                draw_main(&mut state, ctx, &mut open);
            });
        }
        assert!(open);
        assert!(state.modal.is_some());
    }

    #[test]
    fn visor_de_script_se_dibuja() {
        let script = crate::db::diff::SyncScript {
            sql: "BEGIN;\nCREATE TABLE t (id INT);\nCOMMIT;\n".to_string(),
            warnings: (0..80)
                .map(|index| format!("advertencia de prueba {index}"))
                .collect(),
            statements: 1,
        };
        let mut viewer = ScriptViewer::new(script);
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            let action = viewer.show(ctx);
            assert!(!action.close);
        });
        assert!(viewer.line_ranges.len() >= 3);
    }
}
