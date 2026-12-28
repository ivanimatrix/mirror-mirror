//! Tipos de estado compartidos por la interfaz de comparación de bases de datos.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::db::diff::{
    BlobMode, ChecksumStats, DiffStats, FilterOperator, KeylessMode, SchemaDiffResult,
};
use crate::db::introspect::DbIntrospector;
use crate::db::model::{SchemaMeta, TableKind};
use crate::db::profile::DbProfile;
use crate::db::ApplyOutcome;
use crate::icons::Icon;

use super::apply::ScriptFile;
use super::conn_modal::{ConnectionForm, Side};
use super::DbUiState;

/// Filtro editable de un lado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FilterForm {
    pub(super) column: String,
    pub(super) operator: FilterOperator,
    pub(super) value: String,
}

impl Default for FilterForm {
    fn default() -> Self {
        Self {
            column: String::new(),
            operator: FilterOperator::Eq,
            value: String::new(),
        }
    }
}

/// Reglas y opciones guardadas para una tabla concreta.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TableRule {
    pub(super) manual_key: String,
    pub(super) blob_mode: BlobMode,
    pub(super) keyless_mode: KeylessMode,
    pub(super) trim_trailing_spaces: bool,
    pub(super) excluded_columns: BTreeSet<String>,
    pub(super) filter_left: FilterForm,
    pub(super) filter_right: FilterForm,
    pub(super) custom_queries_enabled: bool,
    pub(super) left_query: String,
    pub(super) right_query: String,
}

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
    /// Perfil usado en la última prueba de conexión (para reintentar tras
    /// aprobar la huella de un host desconocido).
    pub(super) test_profile: Option<DbProfile>,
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

/// Acción que debe reintentarse tras aprobar la huella de un host.
#[derive(Debug, Clone)]
pub(super) enum HostKeyRetry {
    /// Reconectar ambos lados y comparar esquemas.
    Introspect,
    /// Repetir la prueba de conexión del lado indicado.
    Test(Side, Box<DbProfile>),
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
            TableStatus::Same => crate::i18n::tr("igual"),
            TableStatus::OnlyLeft => crate::i18n::tr("solo izquierda"),
            TableStatus::OnlyRight => crate::i18n::tr("solo derecha"),
            TableStatus::Modified => crate::i18n::tr("modificada"),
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
            TableKind::Table => crate::i18n::tr("tabla"),
            TableKind::View => crate::i18n::tr("vista"),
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
    DataProgress {
        task: u64,
        left_only: u64,
        right_only: u64,
        modified: u64,
    },
    DataChecksum {
        task: u64,
        stats: ChecksumStats,
    },
    ScriptReady {
        result: Result<ScriptFile, String>,
    },
    Applied {
        task: u64,
        result: Result<ApplyOutcome, String>,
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
    ReportSaved(Result<String, String>),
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
            Some(version) => format!("{profile} · {version}", profile = profile, version = version),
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
            format!("{profile} | {table}", profile = profile, table = table)
        } else {
            format!("{profile} | {schema}.{table}", profile = profile, schema = schema, table = table)
        };
        match &state.version {
            Some(version) => format!("{base} · {version}", base = base, version = version),
            None => base,
        }
    }

    pub(super) fn cancel_all(&mut self) {
        let applying = self.apply_task.is_some();
        let comparing = self.data_task.is_some();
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
        if comparing {
            // El almacén temporal se libera al cancelar: no debe quedar en disco
            // ni consumir espacio tras una comparación abandonada.
            self.grid.release_store();
        }
        self.running = false;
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
        self.status = if applying {
            crate::i18n::tr("Operación cancelada: si el script ya estaba aplicándose puede haber cambios parciales. Revisa el esquema.")
                .to_string()
        } else {
            crate::i18n::tr("Operación cancelada.").to_string()
        };
    }
}
