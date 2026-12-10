//! Módulo de comparación de bases de datos (`Schema Diff` + `Data Diff`).
//!
//! La implementación se organiza por fases. La Fase 1 incluye el modelo
//! canónico, los errores, el introspector de SQLite y el diff de esquema con
//! DDL canónico. La Fase 2 añade los perfiles con secretos en el llavero, el
//! túnel SSH y los introspectores de PostgreSQL y MySQL. La Fase 3 añade el
//! motor de *data diff* en streaming, la Fase 4 el generador de SQL de
//! sincronización y la Fase 5 la interfaz gráfica (`ui`).

pub mod connection;
pub mod diff;
pub mod error;
pub mod introspect;
pub mod model;
pub mod profile;
pub mod report;
pub mod sql_script;
pub mod ui;

pub use connection::{ApplyOutcome, ApplyStatus, DbPool, DbPoolInner, SshTunnelGuard};
pub use diff::{
    build_plan, data_diff_channel, hash_values, run_data_diff, spawn_data_diff, BlobMode, CellDiff,
    ChecksumStats, CustomQueries, DataDiffEvent, DataDiffOptions, DataDiffPlan, DataSide,
    DiffColumn, DiffMode, DiffSide, DiffStats, DiffStore, FilterCondition, FilterOperator,
    FilterValue, KeyColumn, KeylessMode, ResolvedFilter, RowDiff, StoreFilter, StreamRow,
};
pub use diff::{diff_introspectors, diff_schemas, SchemaDiffResult, TableChange};
pub use diff::{
    generate_ddl_script, generate_dml_script, generate_sync_script, plan_ddl, write_ddl_script,
    DdlOperation, DdlPlan, DmlScriptBuilder, FileSink, RiskCounts, RiskLevel, ScriptSink,
    SyncDirection, SyncOptions, SyncScript, DEFAULT_INSERT_BATCH_SIZE,
};
pub use error::DbError;
pub use introspect::sqlite::SqliteIntrospector;
pub use introspect::{DbIntrospector, SchemaIntrospector};
pub use model::{
    CanonicalType, CanonicalValue, Catalog, Column, Constraint, DbEngine, Index, Schema,
    SchemaMeta, Table, TableKind,
};
pub use profile::{DbProfile, SecretKind, SshAuth, SshTunnelProfile};
pub use ui::DbUiState;
