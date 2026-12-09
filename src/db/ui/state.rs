//! Tipos de estado compartidos por la interfaz de comparación de bases de datos.

use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::db::diff::{DiffStats, SchemaDiffResult};
use crate::db::introspect::DbIntrospector;
use crate::db::model::{SchemaMeta, TableKind};
use crate::icons::Icon;

use super::conn_modal::{ConnectionForm, Side};
use super::DbUiState;

/// Pestaña activa de la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DbTab {
    Connections,
    Schema,
    Data,
}

/// Estado de una de las dos conexiones.
#[derive(Default)]
pub(super) struct SideState {
    pub(super) form: ConnectionForm,
    pub(super) profile_index: Option<usize>,
    pub(super) schemas: Vec<String>,
    pub(super) schema: String,
    /// Versión del servidor obtenida al probar o comparar la conexión.
    pub(super) version: Option<String>,
    pub(super) meta: Option<SchemaMeta>,
    pub(super) tables: Vec<TableRow>,
    pub(super) status: String,
    pub(super) error: Option<String>,
    pub(super) busy: bool,
    pub(super) cancel: Option<CancellationToken>,
    /// Identificador de la prueba de conexión en curso (0 = ninguna).
    pub(super) test_task: u64,
    /// Conexión reutilizable para introspección y data diff.
    pub(super) introspector: Option<Arc<DbIntrospector>>,
}

impl SideState {
    pub(super) fn cancel_test(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.test_task = 0;
        self.busy = false;
    }

    pub(super) fn reset_connection(&mut self) {
        self.meta = None;
        self.schemas.clear();
        self.schema.clear();
        self.version = None;
        self.tables.clear();
        self.status.clear();
        self.error = None;
        self.introspector = None;
        self.cancel_test();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableStatus {
    Same,
    OnlyLeft,
    OnlyRight,
    Modified,
}

impl TableStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            TableStatus::Same => "igual",
            TableStatus::OnlyLeft => "solo izquierda",
            TableStatus::OnlyRight => "solo derecha",
            TableStatus::Modified => "modificada",
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            TableStatus::Same => Icon::Eq,
            TableStatus::OnlyLeft => Icon::TriL,
            TableStatus::OnlyRight => Icon::TriR,
            TableStatus::Modified => Icon::Neq,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TableRow {
    pub(super) name: String,
    pub(super) kind: TableKind,
    pub(super) status: TableStatus,
    pub(super) columns: usize,
}

impl TableRow {
    pub(super) fn kind_label(&self) -> &'static str {
        match self.kind {
            TableKind::Table => "tabla",
            TableKind::View => "vista",
        }
    }
}

/// Resultado de la introspección de ambos lados.
pub(super) struct Introspection {
    pub(super) left_introspector: Arc<DbIntrospector>,
    pub(super) right_introspector: Arc<DbIntrospector>,
    pub(super) left_schemas: Vec<String>,
    pub(super) right_schemas: Vec<String>,
    pub(super) left_version: Option<String>,
    pub(super) right_version: Option<String>,
    pub(super) left_meta: SchemaMeta,
    pub(super) right_meta: SchemaMeta,
    pub(super) result: SchemaDiffResult,
    pub(super) left_schema: String,
    pub(super) right_schema: String,
}

/// Resultado de probar una conexión: esquemas disponibles y versión del motor.
#[derive(Clone)]
pub(super) struct ConnectionProbe {
    pub(super) schemas: Vec<String>,
    pub(super) version: Option<String>,
}

/// Mensajes que llegan desde las tareas de fondo.
pub(super) enum UiMsg {
    Tested {
        side: Side,
        task: u64,
        result: Result<ConnectionProbe, String>,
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
        result: Result<ConnectionProbe, String>,
    },
    Saved(Result<PathBuf, String>),
    ProfilesSaved(Result<(), String>),
}

#[derive(Default)]
pub(super) struct ScriptAction {
    pub(super) copy: bool,
    pub(super) save: bool,
    pub(super) close: bool,
}

#[derive(Clone, Copy)]
pub(super) enum SideAction {
    Edit,
    Test,
    Save,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ApplyAction {
    None,
    Cancel,
    Apply,
    DryRun,
}

impl DbUiState {
    pub(super) fn side_mut(&mut self, side: Side) -> &mut SideState {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    pub(super) fn side_ref(&self, side: Side) -> &SideState {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    /// Conexión de un lado con la versión del motor si ya se conoce.
    pub(super) fn side_connection_label(&self, side: Side) -> String {
        let state = self.side_ref(side);
        let profile = if state.form.name.trim().is_empty() {
            state.form.summary()
        } else {
            format!("{} | {}", state.form.name.trim(), state.form.summary())
        };
        match &state.version {
            Some(version) => format!("{profile} · {version}"),
            None => profile,
        }
    }

    pub(super) fn side_definition_label(&self, side: Side) -> String {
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
        let base = if schema.is_empty() {
            format!("{profile} | {table}")
        } else {
            format!("{profile} | {schema}.{table}")
        };
        match &state.version {
            Some(version) => format!("{base} · {version}"),
            None => base,
        }
    }

    pub(super) fn cancel_all(&mut self) {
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
}
