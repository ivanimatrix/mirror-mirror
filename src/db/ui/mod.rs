//! Integración de la comparación de bases de datos en `eframe`/`egui`.
//!
//! Toda la E/S (conexión, introspección, data diff y guardado del script) se
//! ejecuta en un runtime Tokio o en hilos de fondo. La interfaz solo consume
//! eventos y dibuja las filas visibles de la grilla.

pub mod conn_modal;
pub mod data_grid;
pub mod schema_view;
mod apply;
mod data;
mod manager;
mod messages;
mod schema;
mod state;
#[cfg(test)]
mod tests;

use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, RichText, Ui};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

use crate::db::diff::{DataDiffEvent, SyncDirection};
use crate::db::profile::{self, DbProfile};
use crate::highlight;
use crate::vault::ConnectionProfile;
use crate::workspace::{DatabaseSide, DatabaseWorkspace};

use apply::{ApplyPrompt, ScriptViewer};
use state::{DbTab, SideState, TableStatus, UiMsg};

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
    }

    /// Perfiles guardados (sin secretos), para el gestor unificado.
    pub fn profiles(&self) -> &[DbProfile] {
        &self.profiles
    }

    /// Instantánea de las dos conexiones configuradas para un workspace.
    pub fn workspace_snapshot(&self) -> DatabaseWorkspace {
        DatabaseWorkspace {
            left: self.workspace_side(&self.left),
            right: self.workspace_side(&self.right),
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
        self.status =
            "Workspace restaurado: revisa las conexiones y pulsa «Conectar y comparar esquema»."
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
            warnings.push(format!(
                "{}: el perfil del workspace no es una conexión de base de datos",
                if left { "Izquierda" } else { "Derecha" }
            ));
            return;
        };
        let index = self.profiles.iter().position(|item| item.id == profile.id);
        let version = self.profile_versions.get(&profile.id).cloned();
        let label = if left { "Izquierda" } else { "Derecha" };
        let state = self.side_mut(if left { Side::Left } else { Side::Right });
        state.reset_connection();
        state.form = ConnectionForm::from_profile(&profile);
        state.profile_index = index;
        state.version = version;
        state.schema = side.schema.clone();
        state.status = if index.is_some() {
            "Perfil guardado cargado desde el workspace.".to_string()
        } else {
            format!("{label}: perfil no encontrado en el gestor; se usan datos del workspace.")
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
}
