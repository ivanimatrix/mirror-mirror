//! Resultados de comparación de esquemas y datos.
//!
//! La Fase 1 incluye el diff de esquema; la Fase 3 añade el motor de
//! *data diff* en streaming y la Fase 4 el generador de SQL de sincronización.

pub mod data_diff;
pub mod schema_diff;
pub mod sync_gen;

pub use data_diff::{
    build_plan, data_diff_channel, hash_values, run_data_diff, spawn_data_diff, BlobMode, CellDiff,
    ChecksumStats, CustomQueries, DataDiffEvent, DataDiffOptions, DataDiffPlan, DataSide,
    DiffColumn, DiffMode, DiffSide, DiffStats, DiffStore, FilterCondition, FilterOperator,
    FilterValue, KeyColumn, KeylessMode, ResolvedFilter, RowDiff, StoreFilter, StreamRow,
    DEFAULT_BLOB_THRESHOLD, DEFAULT_CHANNEL_CAPACITY, DEFAULT_CHUNK_SIZE,
};
pub use schema_diff::{diff_introspectors, diff_schemas, SchemaDiffResult, TableChange};
pub use sync_gen::{
    generate_ddl_script, generate_dml_script, generate_sync_script, plan_ddl, write_ddl_script,
    DdlOperation, DdlPlan, DmlScriptBuilder, FileSink, RiskCounts, RiskLevel, ScriptSink,
    SyncDirection, SyncOptions, SyncScript, DEFAULT_INSERT_BATCH_SIZE,
};
