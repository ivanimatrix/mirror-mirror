//! Integración de la comparación de bases de datos en `eframe`/`egui`.
//!
//! Toda la E/S (conexión, introspección, data diff y guardado del script) se
//! ejecuta en un runtime Tokio o en hilos de fondo. La interfaz solo consume
//! eventos y dibuja las filas visibles de la grilla.

mod apply;
pub mod conn_modal;
mod data;
pub mod data_grid;
mod manager;
mod messages;
mod schema;
pub mod schema_view;
mod script_view;
mod state;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Color32, RichText, Ui};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

use crate::db::diff::{BlobMode, FilterOperator, KeylessMode, SyncDirection};
use crate::db::profile::{self, DbProfile};
use crate::db::report::ReportFormat;
use crate::highlight;
use crate::vault::ConnectionProfile;
use crate::workspace::{
    DatabaseFilter, DatabaseRecent, DatabaseSession, DatabaseSide, DatabaseTableRule,
    DatabaseWorkspace,
};

use apply::{ApplyPrompt, ScriptViewer};
use state::{DbTab, FilterForm, HostKeyRetry, SideState, TableRule, TableStatus, UiMsg};

pub use conn_modal::{ConnAction, ConnModal, ConnTarget, ConnectionForm, Side};
pub use data_grid::{DataGridState, DiffFilter};
pub use schema_view::{SchemaMode, SchemaViewState};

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
    blob_mode: BlobMode,
    keyless_mode: KeylessMode,
    trim_trailing_spaces: bool,
    excluded_columns: BTreeSet<String>,
    filter_left: FilterForm,
    filter_right: FilterForm,
    custom_queries_enabled: bool,
    left_query: String,
    right_query: String,
    table_rules: BTreeMap<String, TableRule>,
    recent_results: Vec<DatabaseRecent>,
    report_format: ReportFormat,
    status: String,
    error: Option<String>,
    running: bool,
    cancel: Option<CancellationToken>,
    rx: Receiver<UiMsg>,
    tx: Sender<UiMsg>,
    runtime: Option<Runtime>,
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
    /// Clave de host desconocida pendiente de aprobación y acción a reintentar.
    host_key_approval: Option<(crate::ssh::HostKeyInfo, HostKeyRetry)>,
    /// Última versión conocida de cada perfil guardado, por identificador.
    profile_versions: std::collections::HashMap<String, String>,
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
            blob_mode: BlobMode::Hash,
            keyless_mode: KeylessMode::Exact,
            trim_trailing_spaces: false,
            excluded_columns: BTreeSet::new(),
            filter_left: FilterForm::default(),
            filter_right: FilterForm::default(),
            custom_queries_enabled: false,
            left_query: String::new(),
            right_query: String::new(),
            table_rules: BTreeMap::new(),
            recent_results: Vec::new(),
            report_format: ReportFormat::Html,
            status: crate::i18n::tr("Elige o crea una conexión a cada lado y pulsa «Conectar y comparar esquema».")
                .to_string(),
            error: None,
            running: false,
            cancel: None,
            rx,
            tx,
            runtime: None,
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
            host_key_approval: None,
            profile_versions: std::collections::HashMap::new(),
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
        self.host_key_window(ctx);
    }

    /// Perfiles guardados (sin secretos), para el gestor unificado.
    pub fn profiles(&self) -> &[DbProfile] {
        &self.profiles
    }

    /// Instantánea de las dos conexiones configuradas para un workspace.
    pub fn workspace_snapshot(&self) -> DatabaseWorkspace {
        let mut rules = self
            .table_rules
            .iter()
            .map(|(name, rule)| (name.clone(), rule_to_workspace(rule)))
            .collect::<BTreeMap<_, _>>();
        if let Some((name, rule)) = self.current_table_rule() {
            rules.insert(name, rule_to_workspace(&rule));
        }
        let recent = self.recent_results.iter().take(20).cloned().collect();
        DatabaseWorkspace {
            left: self.workspace_side(&self.left),
            right: self.workspace_side(&self.right),
            session: DatabaseSession {
                table: self.selected_table.clone(),
                direction: match self.direction {
                    SyncDirection::LeftToRight => "left_to_right".to_string(),
                    SyncDirection::RightToLeft => "right_to_left".to_string(),
                },
                table_rules: rules,
                recent,
            },
        }
    }

    fn workspace_side(&self, state: &SideState) -> Option<DatabaseSide> {
        let profile = state
            .profile_index
            .and_then(|index| self.profiles.get(index).cloned())
            .or_else(|| state.form.to_profile().ok())?;
        Some(DatabaseSide {
            connection: ConnectionProfile::from_database(&profile),
            schema: state.schema.clone(),
        })
    }

    /// Restaura las dos conexiones de un workspace sin abrir conexiones de red.
    /// Devuelve avisos para los perfiles que no se pudieron reconstruir.
    pub fn restore_workspace_sides(&mut self, workspace: &DatabaseWorkspace) -> Vec<String> {
        self.leave();
        self.left = SideState::default();
        self.right = SideState::default();
        self.schema = None;
        self.selected_table = None;
        self.grid.clear(None);
        self.tab = DbTab::Connections;
        self.error = None;
        let mut warnings = Vec::new();
        self.restore_workspace_side(true, workspace.left.as_ref(), &mut warnings);
        self.restore_workspace_side(false, workspace.right.as_ref(), &mut warnings);
        self.direction = match workspace.session.direction.as_str() {
            "right_to_left" => SyncDirection::RightToLeft,
            _ => SyncDirection::LeftToRight,
        };
        self.table_rules = workspace
            .session
            .table_rules
            .iter()
            .map(|(name, rule)| (name.clone(), rule_from_workspace(rule)))
            .collect();
        self.recent_results = workspace.session.recent.iter().take(20).cloned().collect();
        self.selected_table = workspace.session.table.clone();
        let selected = self.selected_table.clone();
        self.load_table_rule(selected.as_deref());
        self.status =
            crate::i18n::tr("Workspace restaurado: revisa las conexiones y pulsa «Conectar y comparar esquema».")
                .to_string();
        warnings
    }

    fn restore_workspace_side(
        &mut self,
        left: bool,
        side: Option<&DatabaseSide>,
        warnings: &mut Vec<String>,
    ) {
        let Some(side) = side else {
            return;
        };
        let Some(profile) = side.connection.to_database() else {
            warnings.push(crate::trf!("{}: el perfil del workspace no es una conexión de base de datos", _0 = if left { crate::i18n::tr("Izquierda") } else { crate::i18n::tr("Derecha") }));
            return;
        };
        let index = self.profiles.iter().position(|item| item.id == profile.id);
        let version = self.profile_versions.get(&profile.id).cloned();
        let label = if left { crate::i18n::tr("Izquierda") } else { crate::i18n::tr("Derecha") };
        let state = self.side_mut(if left { Side::Left } else { Side::Right });
        state.reset_connection();
        state.form = ConnectionForm::from_profile(&profile);
        state.profile_index = index;
        state.version = version;
        state.schema = side.schema.clone();
        state.status = if index.is_some() {
            crate::i18n::tr("Perfil guardado cargado desde el workspace.").to_string()
        } else {
            crate::trf!("{label}: perfil no encontrado en el gestor; se usan datos del workspace.", label = label)
        };
    }

    /// Abre el administrador de conexiones en un perfil concreto.
    pub fn open_manager_for(&mut self, id: &str) {
        self.manager_open = true;
        self.manager_delete = None;
        if let Some(index) = self.profiles.iter().position(|profile| profile.id == id) {
            self.manager_selected = Some(index);
        }
    }

    /// Elimina un perfil y sus secretos desde fuera del administrador.
    pub fn delete_profile_by_id(&mut self, id: &str, ctx: &egui::Context) {
        if let Some(index) = self.profiles.iter().position(|profile| profile.id == id) {
            self.delete_manager_profile(index, ctx);
        }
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

    fn window_ui(&mut self, ui: &mut Ui) {
        let palette = db_palette(ui);
        let profiles = self.profiles.clone();
        let mut pending_side: Option<(Side, ConnectionForm, Option<usize>)> = None;
        let mut swap = false;
        let mut test_both = false;
        let mut refresh = false;
        let mut generate = false;
        let mut apply_changes = false;

        // ── Toolbar de sesión DB (6.1) ───────────────────────────────
        egui::Frame::none()
            .fill(palette.bg_chrome)
            .inner_margin(egui::Margin::symmetric(8.0, 5.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for side in [Side::Left, Side::Right] {
                        let state = self.side_ref(side);
                        let text = if state.form.name.trim().is_empty() {
                            state.form.summary()
                        } else {
                            state.form.name.clone()
                        };
                        egui::ComboBox::from_id_salt(format!("db-session-{side:?}"))
                            .selected_text(RichText::new(text).size(11.5))
                            .width(185.0)
                            .show_ui(ui, |ui| {
                                for (index, profile) in profiles.iter().enumerate() {
                                    let label =
                                        format!("{} ({})", profile.name, profile.engine.name());
                                    if ui
                                        .selectable_label(state.profile_index == Some(index), label)
                                        .clicked()
                                    {
                                        pending_side = Some((
                                            side,
                                            ConnectionForm::from_profile(profile),
                                            Some(index),
                                        ));
                                    }
                                }
                            });
                        if side == Side::Left
                            && crate::icons::icon_small_button(
                                ui,
                                crate::icons::Icon::Swap,
                                crate::i18n::tr("Intercambia los lados izquierdo y derecho"),
                                true,
                            )
                            .clicked()
                        {
                            swap = true;
                        }
                    }
                    ui.separator();
                    let ready = self.left.form.is_ready() && self.right.form.is_ready();
                    if ui
                        .add_enabled(
                            ready && !self.running,
                            egui::Button::new(crate::i18n::tr("Test Connections")),
                        )
                        .on_hover_text(crate::i18n::tr("Prueba ambas conexiones en paralelo"))
                        .clicked()
                    {
                        test_both = true;
                    }
                    if ui
                        .add_enabled(!self.running, egui::Button::new(crate::i18n::tr("Refresh Diff")))
                        .on_hover_text(crate::i18n::tr("Vuelve a introspeccionar y comparar ambos esquemas"))
                        .clicked()
                    {
                        refresh = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can_apply = !self.running
                            && self.selected_table.is_some()
                            && self.left.meta.is_some()
                            && self.right.meta.is_some();
                        if db_primary_button(ui, &palette, crate::i18n::tr("Apply Changes…"), can_apply).clicked()
                        {
                            apply_changes = true;
                        }
                        if ui
                            .add_enabled(
                                !self.running && self.left.meta.is_some(),
                                egui::Button::new(crate::i18n::tr("Generate Sync Script ⚡")),
                            )
                            .on_hover_text(crate::i18n::tr("Genera DDL + DML en una transacción"))
                            .clicked()
                        {
                            generate = true;
                        }
                    });
                });
            });

        // ── Modo de comparación segmentado ───────────────────────────
        egui::Frame::none()
            .fill(palette.bg_base)
            .inner_margin(egui::Margin::symmetric(8.0, 4.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let schema_count = self
                        .left
                        .tables
                        .iter()
                        .filter(|row| row.status != TableStatus::Same)
                        .count();
                    let data_count = self.grid.total();
                    if db_mode_button(ui, &palette, crate::i18n::tr("Conexiones"), self.tab == DbTab::Connections)
                        .clicked()
                    {
                        self.tab = DbTab::Connections;
                    }
                    if db_mode_button(
                        ui,
                        &palette,
                        &crate::trf!("Schema Diff ({schema_count})", schema_count = schema_count),
                        self.tab == DbTab::Schema,
                    )
                    .clicked()
                    {
                        self.tab = DbTab::Schema;
                    }
                    if db_mode_button(
                        ui,
                        &palette,
                        &crate::trf!("Data Diff ({data_count})", data_count = data_count),
                        self.tab == DbTab::Data,
                    )
                    .clicked()
                    {
                        self.tab = DbTab::Data;
                    }
                    if self.running {
                        ui.add_space(6.0);
                        ui.spinner();
                        if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                            self.cancel_all();
                        }
                    }
                });
            });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.label(
            RichText::new(&self.status)
                .size(10.5)
                .color(palette.text_muted),
        );
        ui.add_space(2.0);
        match self.tab {
            DbTab::Connections => self.connections_tab(ui),
            DbTab::Schema => self.schema_tab(ui),
            DbTab::Data => self.data_tab(ui),
        }

        // ── Acciones diferidas del toolbar ───────────────────────────
        if let Some((side, form, index)) = pending_side {
            self.cancel_all();
            self.schema = None;
            self.selected_table = None;
            self.grid.clear(None);
            let state = self.side_mut(side);
            state.reset_connection();
            state.form = form;
            state.profile_index = index;
            state.schema =
                schema::default_schema(state.form.engine, &state.schemas, &state.form.database);
            self.status = crate::i18n::tr("Perfil cambiado. Pulsa «Refresh Diff» para comparar.").to_string();
        }
        if swap {
            self.cancel_all();
            std::mem::swap(&mut self.left, &mut self.right);
            self.schema = None;
            self.grid.clear(None);
            self.selected_table = None;
            self.status = crate::i18n::tr("Lados intercambiados. Pulsa «Refresh Diff».").to_string();
        }
        if test_both {
            let ctx = ui.ctx().clone();
            for side in [Side::Left, Side::Right] {
                let form = self.side_ref(side).form.clone();
                if let Ok(profile) = form.to_profile() {
                    self.start_test(side, profile, &ctx);
                }
            }
        }
        if refresh {
            self.start_introspection(ui.ctx());
        }
        if generate {
            self.generate_script(ui.ctx(), true);
        }
        if apply_changes {
            self.prepare_apply(self.direction);
        }
    }
}

fn db_palette(ui: &Ui) -> crate::ui::ThemePalette {
    crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
        crate::ui::ThemeMode::Dark
    } else {
        crate::ui::ThemeMode::Light
    })
}

fn db_mode_button(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    label: &str,
    active: bool,
) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    let pad = egui::vec2(9.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, border, fg) = if active {
            (
                palette.accent.linear_multiply(0.16),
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
            egui::Rounding::same(3.0),
            fill,
            egui::Stroke::new(1.0_f32, border),
        );
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    resp
}

fn db_primary_button(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let button = egui::Button::new(RichText::new(label).strong().color(palette.accent_text))
        .fill(palette.accent)
        .rounding(4.0)
        .stroke(egui::Stroke::NONE);
    ui.add_enabled(enabled, button)
}

fn blob_mode_key(mode: BlobMode) -> &'static str {
    match mode {
        BlobMode::Exclude => "exclude",
        BlobMode::Size => "size",
        BlobMode::Hash => "hash",
        BlobMode::Full => "full",
    }
}

fn blob_mode_from_key(value: &str) -> BlobMode {
    match value {
        "exclude" => BlobMode::Exclude,
        "size" => BlobMode::Size,
        "full" => BlobMode::Full,
        _ => BlobMode::Hash,
    }
}

fn keyless_mode_key(mode: KeylessMode) -> &'static str {
    match mode {
        KeylessMode::Exact => "exact",
        KeylessMode::Checksum => "checksum",
    }
}

fn keyless_mode_from_key(value: &str) -> KeylessMode {
    match value {
        "checksum" => KeylessMode::Checksum,
        _ => KeylessMode::Exact,
    }
}

fn filter_to_workspace(filter: &FilterForm) -> DatabaseFilter {
    DatabaseFilter {
        column: filter.column.clone(),
        operator: filter.operator.label().to_string(),
        value: filter.value.clone(),
    }
}

fn filter_from_workspace(filter: &DatabaseFilter) -> FilterForm {
    let operator = [
        FilterOperator::Eq,
        FilterOperator::NotEq,
        FilterOperator::Less,
        FilterOperator::LessEq,
        FilterOperator::Greater,
        FilterOperator::GreaterEq,
        FilterOperator::Like,
        FilterOperator::IsNull,
        FilterOperator::IsNotNull,
    ]
    .into_iter()
    .find(|operator| operator.label() == filter.operator)
    .unwrap_or(FilterOperator::Eq);
    FilterForm {
        column: filter.column.clone(),
        operator,
        value: filter.value.clone(),
    }
}

fn rule_to_workspace(rule: &TableRule) -> DatabaseTableRule {
    DatabaseTableRule {
        manual_key: rule.manual_key.clone(),
        blob_mode: blob_mode_key(rule.blob_mode).to_string(),
        keyless_mode: keyless_mode_key(rule.keyless_mode).to_string(),
        trim_trailing_spaces: rule.trim_trailing_spaces,
        excluded_columns: rule.excluded_columns.iter().cloned().collect(),
        filter_left: filter_to_workspace(&rule.filter_left),
        filter_right: filter_to_workspace(&rule.filter_right),
        custom_queries_enabled: rule.custom_queries_enabled,
        left_query: rule.left_query.clone(),
        right_query: rule.right_query.clone(),
    }
}

fn rule_from_workspace(rule: &DatabaseTableRule) -> TableRule {
    TableRule {
        manual_key: rule.manual_key.clone(),
        blob_mode: blob_mode_from_key(&rule.blob_mode),
        keyless_mode: keyless_mode_from_key(&rule.keyless_mode),
        trim_trailing_spaces: rule.trim_trailing_spaces,
        excluded_columns: rule.excluded_columns.iter().cloned().collect(),
        filter_left: filter_from_workspace(&rule.filter_left),
        filter_right: filter_from_workspace(&rule.filter_right),
        custom_queries_enabled: rule.custom_queries_enabled,
        left_query: rule.left_query.clone(),
        right_query: rule.right_query.clone(),
    }
}
