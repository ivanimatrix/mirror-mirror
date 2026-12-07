//! Motor de *data diff* en streaming (`Two-Pointer Sorted Merge-Join`).
//!
//! La comparación mantiene como máximo una fila en memoria por lado. Cada fila
//! se convierte a [`CanonicalValue`], se resume con BLAKE3 y se emite en
//! *chunks* acotados a través de un canal de Tokio; cuando el consumidor va más
//! lento, el envío suspende la lectura de los sockets (backpressure).
//!
//! El algoritmo exige que ambos lados estén ordenados por la misma clave. Para
//! claves de texto se fuerza orden binario (`COLLATE "C"` en PostgreSQL,
//! `BINARY` en MySQL y `COLLATE BINARY` en SQLite) y se verifica la
//! monotonicidad de cada stream: si una fila no avanza estrictamente respecto
//! de la anterior se devuelve [`DbError::SortOrderViolation`].
//!
//! Cuando no existe una clave única utilizable se usa el **modo checksum**:
//! recuento de filas más una reducción conmutativa (XOR y suma) de los hashes
//! BLAKE3, sin ordenar y sin almacenar filas.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use futures::stream::BoxStream;
use futures::StreamExt;
use sqlx::mysql::{MySqlPool, MySqlRow};
use sqlx::postgres::{PgPool, PgRow};
use sqlx::sqlite::{SqlitePool, SqliteRow};
use sqlx::{Row, TypeInfo, ValueRef};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::model::{
    normalize_f64, quote_ident as quote_ident_sql, CanonicalType, CanonicalValue, Column, Table,
    TableKind,
};
use crate::db::{DbEngine, DbError};

/// Umbral por defecto para resumir BLOBs grandes con BLAKE3.
pub const DEFAULT_BLOB_THRESHOLD: usize = 65_536;
/// Tamaño máximo de cada lote enviado a la interfaz.
pub const DEFAULT_CHUNK_SIZE: usize = 256;
/// Capacidad del canal de resultados (backpressure).
pub const DEFAULT_CHANNEL_CAPACITY: usize = 32;

/// Lado de la comparación.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSide {
    Left,
    Right,
}

/// Modo de comparación de datos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffMode {
    /// Merge-join ordenado con clave única.
    #[default]
    Merge,
    /// Igualdad global mediante `COUNT(*)` + XOR de hashes.
    Checksum,
}

/// Opciones configurables del motor de datos.
#[derive(Debug, Clone)]
pub struct DataDiffOptions {
    /// Ignora espacios finales en valores de texto (`CHAR(N)` vs `VARCHAR(N)`).
    pub trim_trailing_spaces: bool,
    /// Los BLOB mayores que este tamaño se guardan como `LargeBlob`.
    pub blob_threshold: usize,
    /// Filas máximas por lote emitido.
    pub chunk_size: usize,
    /// Capacidad del canal de resultados.
    pub channel_capacity: usize,
    /// Clave manual de ordenamiento. Solo se usa si la tabla no tiene
    /// `PRIMARY KEY` ni una clave `UNIQUE NOT NULL` utilizable en ambos lados.
    pub key_columns: Option<Vec<String>>,
}

impl Default for DataDiffOptions {
    fn default() -> Self {
        Self {
            trim_trailing_spaces: false,
            blob_threshold: DEFAULT_BLOB_THRESHOLD,
            chunk_size: DEFAULT_CHUNK_SIZE,
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
            key_columns: None,
        }
    }
}

impl DataDiffOptions {
    fn sanitized(mut self) -> Self {
        if self.blob_threshold == 0 {
            self.blob_threshold = DEFAULT_BLOB_THRESHOLD;
        }
        if self.chunk_size == 0 {
            self.chunk_size = DEFAULT_CHUNK_SIZE;
        }
        if self.channel_capacity == 0 {
            self.channel_capacity = DEFAULT_CHANNEL_CAPACITY;
        }
        self
    }
}

/// Columna proyectada en la intersección de ambas tablas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffColumn {
    pub name: String,
    pub left_type: CanonicalType,
    pub right_type: CanonicalType,
}

/// Columna que forma parte de la clave de ordenamiento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyColumn {
    pub name: String,
    pub left_type: CanonicalType,
    pub right_type: CanonicalType,
    /// `true` si alguno de los dos lados acepta `NULL`.
    pub nullable: bool,
}

impl KeyColumn {
    /// `true` si el tipo del lado indicado es texto con collation.
    fn is_text_like(&self, side: DiffSide) -> bool {
        match side {
            DiffSide::Left => is_text_like(&self.left_type),
            DiffSide::Right => is_text_like(&self.right_type),
        }
    }

    /// Cláusula `ORDER BY` que garantiza el mismo orden en ambos motores.
    fn order_clause(&self, engine: DbEngine, side: DiffSide) -> String {
        let column = quote_ident(engine, &self.name);
        let mut parts = Vec::with_capacity(2);
        if self.nullable {
            // NULL primero en los tres motores, igual que el orden derivado de
            // `CanonicalValue` (la variante `Null` es la menor).
            parts.push(format!("({column} IS NULL) DESC"));
        }
        let ordered = if self.is_text_like(side) {
            match engine {
                DbEngine::Postgres => format!("{column} COLLATE \"C\" ASC"),
                DbEngine::MySql => format!("BINARY {column} ASC"),
                DbEngine::Sqlite => format!("{column} COLLATE BINARY ASC"),
            }
        } else {
            format!("{column} ASC")
        };
        parts.push(ordered);
        parts.join(", ")
    }
}

/// Plan completo de comparación de una tabla.
#[derive(Debug, Clone)]
pub struct DataDiffPlan {
    pub left_schema: String,
    pub right_schema: String,
    pub left_table: String,
    pub right_table: String,
    pub columns: Vec<DiffColumn>,
    pub key: Vec<KeyColumn>,
    pub excluded_left: Vec<String>,
    pub excluded_right: Vec<String>,
    pub mode: DiffMode,
    pub options: DataDiffOptions,
}

impl DataDiffPlan {
    /// Esquema del lado indicado.
    pub fn schema(&self, side: DiffSide) -> &str {
        match side {
            DiffSide::Left => &self.left_schema,
            DiffSide::Right => &self.right_schema,
        }
    }

    /// Tabla del lado indicado.
    pub fn table(&self, side: DiffSide) -> &str {
        match side {
            DiffSide::Left => &self.left_table,
            DiffSide::Right => &self.right_table,
        }
    }

    /// `SELECT` que alimenta el stream de un lado.
    ///
    /// En modo merge incluye el `ORDER BY` con collation binaria para claves de
    /// texto; en modo checksum no ordena.
    pub fn select_sql(&self, side: DiffSide, engine: DbEngine) -> String {
        let columns = self
            .columns
            .iter()
            .map(|column| quote_ident(engine, &column.name))
            .collect::<Vec<_>>()
            .join(", ");
        let from = qualified_table(engine, self.schema(side), self.table(side));
        let mut sql = format!("SELECT {columns} FROM {from}");

        if self.mode == DiffMode::Merge && !self.key.is_empty() {
            let order = self
                .key
                .iter()
                .map(|key| key.order_clause(engine, side))
                .collect::<Vec<_>>()
                .join(", ");
            sql.push_str(" ORDER BY ");
            sql.push_str(&order);
        }
        sql
    }

    fn types(&self, side: DiffSide) -> Vec<CanonicalType> {
        self.columns
            .iter()
            .map(|column| match side {
                DiffSide::Left => column.left_type.clone(),
                DiffSide::Right => column.right_type.clone(),
            })
            .collect()
    }

    fn key_indices(&self) -> Result<Vec<usize>, DbError> {
        self.key
            .iter()
            .map(|key| {
                self.columns
                    .iter()
                    .position(|column| column.name == key.name)
                    .ok_or_else(|| {
                        DbError::DataDiff(format!(
                            "la clave '{}' no está en la proyección de columnas",
                            key.name
                        ))
                    })
            })
            .collect()
    }
}

/// Fila normalizada que viaja por el stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRow {
    /// Valores de la clave de ordenamiento, sin recortar.
    pub pk: Box<[CanonicalValue]>,
    /// Todos los valores proyectados (con recorte opcional de espacios).
    pub values: Box<[CanonicalValue]>,
    /// BLAKE3 de `values`.
    pub row_hash: [u8; 32],
}

/// Diferencia de una fila.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowDiff {
    /// La fila solo existe a la izquierda.
    LeftOnly(StreamRow),
    /// La fila solo existe a la derecha.
    RightOnly(StreamRow),
    /// La fila existe en ambos lados con la misma clave pero distinto contenido.
    Modified {
        pk: Box<[CanonicalValue]>,
        left: StreamRow,
        right: StreamRow,
        /// Índices de las columnas que difieren.
        diff_cols: Vec<u16>,
    },
}

impl RowDiff {
    /// Clave de la fila.
    pub fn key(&self) -> &[CanonicalValue] {
        match self {
            RowDiff::LeftOnly(row) | RowDiff::RightOnly(row) => &row.pk,
            RowDiff::Modified { pk, .. } => pk,
        }
    }

    /// Diferencias de celda de una fila modificada.
    pub fn cell_diffs(&self, plan: &DataDiffPlan) -> Vec<CellDiff> {
        match self {
            RowDiff::Modified {
                left,
                right,
                diff_cols,
                ..
            } => diff_cols
                .iter()
                .filter_map(|&index| {
                    let index = usize::from(index);
                    Some(CellDiff {
                        column: plan.columns.get(index)?.name.clone(),
                        left: left.values.get(index)?.clone(),
                        right: right.values.get(index)?.clone(),
                    })
                })
                .collect(),
            RowDiff::LeftOnly(_) | RowDiff::RightOnly(_) => Vec::new(),
        }
    }
}

/// Diferencia de una celda concreta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellDiff {
    pub column: String,
    pub left: CanonicalValue,
    pub right: CanonicalValue,
}

/// Resumen del modo checksum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecksumStats {
    pub left_count: u64,
    pub right_count: u64,
    pub equal: bool,
}

/// Estadísticas finales de la comparación.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub mode: DiffMode,
    pub identical_rows: u64,
    pub left_only: u64,
    pub right_only: u64,
    pub modified: u64,
    pub total_left: u64,
    pub total_right: u64,
}

/// Eventos incrementales enviados a la interfaz.
#[derive(Debug, Clone)]
pub enum DataDiffEvent {
    /// Lote de diferencias de fila.
    Chunk(Vec<RowDiff>),
    /// Resultado del modo checksum (no hay diferencias por fila).
    Checksum(ChecksumStats),
    /// Estadísticas finales.
    Finished(DiffStats),
}

/// Fuente de datos de un lado de la comparación.
#[derive(Debug, Clone)]
pub enum DataSide {
    Postgres(PgPool),
    MySql(MySqlPool),
    Sqlite(SqlitePool),
}

impl DataSide {
    /// Extrae el pool concreto de un [`DbPool`].
    pub fn from_pool(pool: &DbPool) -> Result<Self, DbError> {
        match pool.engine() {
            DbEngine::Postgres => pool
                .postgres()
                .cloned()
                .map(DataSide::Postgres)
                .ok_or_else(|| DbError::DataDiff("el pool no es de PostgreSQL".into())),
            DbEngine::MySql => pool
                .mysql()
                .cloned()
                .map(DataSide::MySql)
                .ok_or_else(|| DbError::DataDiff("el pool no es de MySQL".into())),
            DbEngine::Sqlite => pool
                .sqlite()
                .cloned()
                .map(DataSide::Sqlite)
                .ok_or_else(|| DbError::DataDiff("el pool no es de SQLite".into())),
        }
    }

    /// Motor de la fuente.
    pub fn engine(&self) -> DbEngine {
        match self {
            DataSide::Postgres(_) => DbEngine::Postgres,
            DataSide::MySql(_) => DbEngine::MySql,
            DataSide::Sqlite(_) => DbEngine::Sqlite,
        }
    }

    fn stream(&self, sql: &str) -> RowStream<'_> {
        match self {
            DataSide::Postgres(pool) => {
                RowStream::Postgres(sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).fetch(pool))
            }
            DataSide::MySql(pool) => {
                RowStream::MySql(sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).fetch(pool))
            }
            DataSide::Sqlite(pool) => {
                RowStream::Sqlite(sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).fetch(pool))
            }
        }
    }
}

enum RowStream<'a> {
    Postgres(BoxStream<'a, Result<PgRow, sqlx::Error>>),
    MySql(BoxStream<'a, Result<MySqlRow, sqlx::Error>>),
    Sqlite(BoxStream<'a, Result<SqliteRow, sqlx::Error>>),
}

impl RowStream<'_> {
    async fn next(
        &mut self,
        types: &[CanonicalType],
        options: &DataDiffOptions,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<CanonicalValue>>, DbError> {
        match self {
            RowStream::Postgres(stream) => {
                let item = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(DbError::Cancelled),
                    item = stream.next() => item,
                };
                match item {
                    Some(Ok(row)) => Ok(Some(decode_postgres_row(&row, types, options)?)),
                    Some(Err(error)) => Err(DbError::Sql(error)),
                    None => Ok(None),
                }
            }
            RowStream::MySql(stream) => {
                let item = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(DbError::Cancelled),
                    item = stream.next() => item,
                };
                match item {
                    Some(Ok(row)) => Ok(Some(decode_mysql_row(&row, types, options)?)),
                    Some(Err(error)) => Err(DbError::Sql(error)),
                    None => Ok(None),
                }
            }
            RowStream::Sqlite(stream) => {
                let item = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err(DbError::Cancelled),
                    item = stream.next() => item,
                };
                match item {
                    Some(Ok(row)) => Ok(Some(decode_sqlite_row(&row, types, options)?)),
                    Some(Err(error)) => Err(DbError::Sql(error)),
                    None => Ok(None),
                }
            }
        }
    }
}

/// Construye el plan de comparación a partir de los metadatos de ambas tablas.
///
/// Proyecta la intersección de columnas, informa las columnas excluidas y
/// elige la clave de ordenamiento: `PRIMARY KEY`, después la primera clave
/// `UNIQUE` con columnas `NOT NULL` en ambos lados, luego la clave manual y,
/// si no hay ninguna, modo checksum.
pub fn build_plan(
    left_schema: &str,
    left_table: &Table,
    right_schema: &str,
    right_table: &Table,
    options: DataDiffOptions,
) -> Result<DataDiffPlan, DbError> {
    if left_table.kind != TableKind::Table || right_table.kind != TableKind::Table {
        return Err(DbError::DataDiff(
            "el data diff solo compara tablas, no vistas".into(),
        ));
    }

    let options = options.sanitized();
    let left_columns: BTreeMap<&str, &Column> = left_table
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();
    let right_columns: BTreeMap<&str, &Column> = right_table
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();

    let mut left_sorted: Vec<&Column> = left_table.columns.iter().collect();
    left_sorted.sort_by_key(|column| column.ordinal);

    let mut columns = Vec::new();
    let mut excluded_left = Vec::new();
    for left_column in left_sorted {
        match right_columns.get(left_column.name.as_str()) {
            Some(right_column) => columns.push(DiffColumn {
                name: left_column.name.clone(),
                left_type: left_column.data_type.clone(),
                right_type: right_column.data_type.clone(),
            }),
            None => excluded_left.push(left_column.name.clone()),
        }
    }

    let mut excluded_right = right_table
        .columns
        .iter()
        .filter(|column| !left_columns.contains_key(column.name.as_str()))
        .map(|column| column.name.clone())
        .collect::<Vec<_>>();
    excluded_left.sort();
    excluded_right.sort();

    if columns.is_empty() {
        return Err(DbError::DataDiff(format!(
            "las tablas '{}' y '{}' no comparten columnas",
            left_table.name, right_table.name
        )));
    }
    if columns.len() > usize::from(u16::MAX) {
        return Err(DbError::DataDiff(
            "la tabla tiene demasiadas columnas para el diff".into(),
        ));
    }

    // Prioridad de la especificación: PRIMARY KEY, después UNIQUE NOT NULL y,
    // por último, la clave elegida manualmente. Si ninguna es utilizable se
    // recurre al modo checksum.
    let key_names = match auto_key(left_table, right_table, &left_columns, &right_columns) {
        Some(candidate) => candidate,
        None => match options.key_columns.clone() {
            Some(key) if !key.is_empty() => key,
            _ => Vec::new(),
        },
    };

    let key = key_names
        .iter()
        .map(|name| {
            let left_column = left_columns.get(name.as_str()).ok_or_else(|| {
                DbError::DataDiff(format!(
                    "la columna de clave '{name}' no existe a la izquierda"
                ))
            })?;
            let right_column = right_columns.get(name.as_str()).ok_or_else(|| {
                DbError::DataDiff(format!(
                    "la columna de clave '{name}' no existe a la derecha"
                ))
            })?;
            validate_key_type(&left_column.data_type, name)?;
            validate_key_type(&right_column.data_type, name)?;
            let left_family = key_family(&left_column.data_type);
            let right_family = key_family(&right_column.data_type);
            if left_family != right_family {
                return Err(DbError::DataDiff(format!(
                    "la columna de clave '{name}' tiene tipos incompatibles entre los dos lados ({} vs {})",
                    left_column.data_type.canonical_name(),
                    right_column.data_type.canonical_name()
                )));
            }
            Ok(KeyColumn {
                name: name.clone(),
                left_type: left_column.data_type.clone(),
                right_type: right_column.data_type.clone(),
                nullable: left_column.nullable || right_column.nullable,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;

    let mode = if key.is_empty() {
        DiffMode::Checksum
    } else {
        DiffMode::Merge
    };

    Ok(DataDiffPlan {
        left_schema: left_schema.to_string(),
        right_schema: right_schema.to_string(),
        left_table: left_table.name.clone(),
        right_table: right_table.name.clone(),
        columns,
        key,
        excluded_left,
        excluded_right,
        mode,
        options,
    })
}

fn auto_key(
    left_table: &Table,
    right_table: &Table,
    left_columns: &BTreeMap<&str, &Column>,
    right_columns: &BTreeMap<&str, &Column>,
) -> Option<Vec<String>> {
    let mut candidates = Vec::new();
    for table in [left_table, right_table] {
        if let Some(primary) = primary_key_columns(table) {
            candidates.push(primary);
        }
        candidates.extend(unique_key_candidates(table));
    }

    candidates.into_iter().find(|candidate| {
        key_candidate_ok(
            candidate,
            left_table,
            right_table,
            left_columns,
            right_columns,
        )
    })
}

/// Comprueba que una candidata sirve para el merge-join en ambos lados:
/// existe en las dos tablas, no admite `NULL`, tiene un tipo comparable y es
/// realmente única a izquierda y derecha (si no, el merge detectaría duplicados
/// como [`DbError::SortOrderViolation`]).
fn key_candidate_ok(
    candidate: &[String],
    left_table: &Table,
    right_table: &Table,
    left_columns: &BTreeMap<&str, &Column>,
    right_columns: &BTreeMap<&str, &Column>,
) -> bool {
    !candidate.is_empty()
        && is_unique_on(left_table, candidate)
        && is_unique_on(right_table, candidate)
        && candidate.iter().all(|name| {
            let Some(left) = left_columns.get(name.as_str()) else {
                return false;
            };
            let Some(right) = right_columns.get(name.as_str()) else {
                return false;
            };
            !left.nullable
                && !right.nullable
                && validate_key_type(&left.data_type, name).is_ok()
                && validate_key_type(&right.data_type, name).is_ok()
                && key_family(&left.data_type) == key_family(&right.data_type)
        })
}

fn is_unique_on(table: &Table, candidate: &[String]) -> bool {
    primary_key_columns(table).is_some_and(|primary| same_column_set(&primary, candidate))
        || unique_key_candidates(table)
            .iter()
            .any(|unique| same_column_set(unique, candidate))
}

fn same_column_set(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().all(|name| right.contains(name))
}

fn primary_key_columns(table: &Table) -> Option<Vec<String>> {
    let mut columns = table
        .columns
        .iter()
        .filter(|column| column.is_primary_key())
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return None;
    }
    columns.sort_by_key(|column| column.primary_key_position);
    Some(
        columns
            .into_iter()
            .map(|column| column.name.clone())
            .collect(),
    )
}

fn unique_key_candidates(table: &Table) -> Vec<Vec<String>> {
    let mut candidates = table
        .indexes
        .values()
        .filter(|index| index.unique && !index.partial && !index.columns.is_empty())
        .filter(|index| {
            index.columns.iter().all(|name| {
                table
                    .columns
                    .iter()
                    .find(|column| column.name == *name)
                    .is_some_and(|column| !column.nullable)
            })
        })
        .map(|index| index.columns.clone())
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Familia de ordenación: dos tipos de la misma familia producen el mismo
/// orden en SQL y en [`CanonicalValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyFamily {
    Boolean,
    Integer,
    Decimal,
    Text,
    Temporal,
}

fn key_family(data_type: &CanonicalType) -> Option<KeyFamily> {
    match data_type {
        CanonicalType::Boolean => Some(KeyFamily::Boolean),
        CanonicalType::Int8
        | CanonicalType::Int16
        | CanonicalType::Int32
        | CanonicalType::Int64 => Some(KeyFamily::Integer),
        CanonicalType::Decimal { .. } => Some(KeyFamily::Decimal),
        CanonicalType::Varchar(_) | CanonicalType::Text | CanonicalType::Uuid => {
            Some(KeyFamily::Text)
        }
        CanonicalType::Date | CanonicalType::Time | CanonicalType::TimestampUtc => {
            Some(KeyFamily::Temporal)
        }
        CanonicalType::Float32
        | CanonicalType::Float64
        | CanonicalType::Blob
        | CanonicalType::Json
        | CanonicalType::Unknown(_) => None,
    }
}

fn validate_key_type(data_type: &CanonicalType, column: &str) -> Result<(), DbError> {
    if matches!(
        data_type,
        CanonicalType::Float32
            | CanonicalType::Float64
            | CanonicalType::Blob
            | CanonicalType::Json
            | CanonicalType::Unknown(_)
    ) {
        return Err(DbError::DataDiff(format!(
            "la columna de clave '{column}' tiene un tipo no soportado para el merge-join: {}",
            data_type.canonical_name()
        )));
    }
    Ok(())
}

/// Solo los tipos textuales con collation necesitan orden binario explícito.
/// `UUID` también se canoniza como texto, pero PostgreSQL no permite aplicarle
/// `COLLATE` y su orden nativo de bytes coincide con el textual.
fn is_text_like(data_type: &CanonicalType) -> bool {
    matches!(data_type, CanonicalType::Varchar(_) | CanonicalType::Text)
}

fn quote_ident(engine: DbEngine, name: &str) -> String {
    match engine {
        DbEngine::MySql => format!("`{}`", name.replace('`', "``")),
        DbEngine::Postgres | DbEngine::Sqlite => quote_ident_sql(name),
    }
}

fn qualified_table(engine: DbEngine, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() {
        quote_ident(engine, table)
    } else {
        format!(
            "{}.{}",
            quote_ident(engine, schema),
            quote_ident(engine, table)
        )
    }
}

/// Crea el canal de eventos con la capacidad configurada.
pub fn data_diff_channel(
    options: &DataDiffOptions,
) -> (mpsc::Sender<DataDiffEvent>, mpsc::Receiver<DataDiffEvent>) {
    mpsc::channel(options.channel_capacity.max(1))
}

/// Lanza la comparación en una tarea de Tokio y devuelve el receptor de eventos.
///
/// El `JoinHandle` entrega las estadísticas finales o el error del motor.
pub fn spawn_data_diff(
    left: DataSide,
    right: DataSide,
    plan: DataDiffPlan,
    cancel: CancellationToken,
) -> (
    mpsc::Receiver<DataDiffEvent>,
    tokio::task::JoinHandle<Result<DiffStats, DbError>>,
) {
    let (tx, rx) = mpsc::channel(plan.options.channel_capacity.max(1));
    let handle = tokio::spawn(async move { run_data_diff(left, right, plan, &cancel, tx).await });
    (rx, handle)
}

/// Ejecuta la comparación y emite los resultados por `tx`.
///
/// La función no acumula filas: solo conserva la fila actual de cada lado y un
/// búfer de `chunk_size` diferencias. `tx.send(...).await` aplica backpressure
/// cuando el consumidor no puede seguir el ritmo.
pub async fn run_data_diff(
    left: DataSide,
    right: DataSide,
    plan: DataDiffPlan,
    cancel: &CancellationToken,
    tx: mpsc::Sender<DataDiffEvent>,
) -> Result<DiffStats, DbError> {
    check_cancel(cancel)?;
    if plan.columns.is_empty() {
        return Err(DbError::DataDiff(
            "no hay columnas para comparar datos".into(),
        ));
    }
    if plan.columns.len() > usize::from(u16::MAX) {
        return Err(DbError::DataDiff(
            "la tabla tiene demasiadas columnas para el diff".into(),
        ));
    }
    if plan.mode == DiffMode::Merge && plan.key.is_empty() {
        return Err(DbError::DataDiff(
            "el modo merge requiere una clave de ordenamiento".into(),
        ));
    }
    let options = plan.options.clone().sanitized();
    match plan.mode {
        DiffMode::Merge => run_merge(&left, &right, &plan, &options, cancel, tx).await,
        DiffMode::Checksum => run_checksum(&left, &right, &plan, &options, cancel, tx).await,
    }
}

async fn run_merge(
    left: &DataSide,
    right: &DataSide,
    plan: &DataDiffPlan,
    options: &DataDiffOptions,
    cancel: &CancellationToken,
    tx: mpsc::Sender<DataDiffEvent>,
) -> Result<DiffStats, DbError> {
    let left_sql = plan.select_sql(DiffSide::Left, left.engine());
    let right_sql = plan.select_sql(DiffSide::Right, right.engine());
    let left_types = plan.types(DiffSide::Left);
    let right_types = plan.types(DiffSide::Right);
    let key_indices = plan.key_indices()?;

    let mut left_stream = left.stream(&left_sql);
    let mut right_stream = right.stream(&right_sql);
    let mut previous_left = None;
    let mut previous_right = None;
    let mut current_left = next_stream_row(
        &mut left_stream,
        &left_types,
        &key_indices,
        options,
        cancel,
        &mut previous_left,
        plan.table(DiffSide::Left),
    )
    .await?;
    let mut current_right = next_stream_row(
        &mut right_stream,
        &right_types,
        &key_indices,
        options,
        cancel,
        &mut previous_right,
        plan.table(DiffSide::Right),
    )
    .await?;

    let mut stats = DiffStats {
        mode: DiffMode::Merge,
        ..DiffStats::default()
    };
    let mut sender = ChunkSender::new(tx.clone(), options.chunk_size);

    loop {
        check_cancel(cancel)?;
        let ordering = match (current_left.as_ref(), current_right.as_ref()) {
            (None, None) => None,
            (Some(_), None) => Some(Ordering::Less),
            (None, Some(_)) => Some(Ordering::Greater),
            (Some(left_row), Some(right_row)) => {
                Some(left_row.pk.as_ref().cmp(right_row.pk.as_ref()))
            }
        };

        match ordering {
            None => break,
            Some(Ordering::Less) => {
                let row = current_left.take().ok_or_else(|| {
                    DbError::DataDiff("fila izquierda ausente en el merge".into())
                })?;
                stats.left_only += 1;
                stats.total_left += 1;
                if !sender.push(RowDiff::LeftOnly(row)).await? {
                    return Ok(stats);
                }
                current_left = next_stream_row(
                    &mut left_stream,
                    &left_types,
                    &key_indices,
                    options,
                    cancel,
                    &mut previous_left,
                    plan.table(DiffSide::Left),
                )
                .await?;
            }
            Some(Ordering::Greater) => {
                let row = current_right
                    .take()
                    .ok_or_else(|| DbError::DataDiff("fila derecha ausente en el merge".into()))?;
                stats.right_only += 1;
                stats.total_right += 1;
                if !sender.push(RowDiff::RightOnly(row)).await? {
                    return Ok(stats);
                }
                current_right = next_stream_row(
                    &mut right_stream,
                    &right_types,
                    &key_indices,
                    options,
                    cancel,
                    &mut previous_right,
                    plan.table(DiffSide::Right),
                )
                .await?;
            }
            Some(Ordering::Equal) => {
                let left_row = current_left.take().ok_or_else(|| {
                    DbError::DataDiff("fila izquierda ausente en el merge".into())
                })?;
                let right_row = current_right
                    .take()
                    .ok_or_else(|| DbError::DataDiff("fila derecha ausente en el merge".into()))?;
                stats.total_left += 1;
                stats.total_right += 1;

                // El hash evita recorrer todas las columnas cuando la fila es
                // idéntica; solo si difiere se calculan los índices exactos.
                if left_row.row_hash == right_row.row_hash {
                    stats.identical_rows += 1;
                } else {
                    let diff_cols = left_row
                        .values
                        .iter()
                        .zip(right_row.values.iter())
                        .enumerate()
                        .filter_map(|(index, (left_value, right_value))| {
                            if left_value == right_value {
                                None
                            } else {
                                u16::try_from(index).ok()
                            }
                        })
                        .collect::<Vec<_>>();

                    if diff_cols.is_empty() {
                        stats.identical_rows += 1;
                    } else {
                        stats.modified += 1;
                        let diff = RowDiff::Modified {
                            pk: left_row.pk.clone(),
                            left: left_row,
                            right: right_row,
                            diff_cols,
                        };
                        if !sender.push(diff).await? {
                            return Ok(stats);
                        }
                    }
                }

                current_left = next_stream_row(
                    &mut left_stream,
                    &left_types,
                    &key_indices,
                    options,
                    cancel,
                    &mut previous_left,
                    plan.table(DiffSide::Left),
                )
                .await?;
                current_right = next_stream_row(
                    &mut right_stream,
                    &right_types,
                    &key_indices,
                    options,
                    cancel,
                    &mut previous_right,
                    plan.table(DiffSide::Right),
                )
                .await?;
            }
        }
    }

    sender.flush().await?;
    let _ = tx.send(DataDiffEvent::Finished(stats)).await;
    Ok(stats)
}

async fn next_stream_row(
    stream: &mut RowStream<'_>,
    types: &[CanonicalType],
    key_indices: &[usize],
    options: &DataDiffOptions,
    cancel: &CancellationToken,
    previous: &mut Option<Box<[CanonicalValue]>>,
    table: &str,
) -> Result<Option<StreamRow>, DbError> {
    let Some(values) = stream.next(types, options, cancel).await? else {
        return Ok(None);
    };

    let mut pk = Vec::with_capacity(key_indices.len());
    for &index in key_indices {
        let value = values.get(index).cloned().ok_or_else(|| {
            DbError::DataDiff(format!(
                "la clave de '{table}' apunta a una columna fuera de la proyección"
            ))
        })?;
        pk.push(value);
    }
    let pk = pk.into_boxed_slice();

    if let Some(previous) = previous.as_ref() {
        if pk.as_ref() <= previous.as_ref() {
            return Err(DbError::SortOrderViolation {
                table: table.to_string(),
            });
        }
    }
    *previous = Some(pk.clone());

    let values = normalize_values(values, options);
    let row_hash = hash_values(&values);

    Ok(Some(StreamRow {
        pk,
        values: values.into_boxed_slice(),
        row_hash,
    }))
}

async fn run_checksum(
    left: &DataSide,
    right: &DataSide,
    plan: &DataDiffPlan,
    options: &DataDiffOptions,
    cancel: &CancellationToken,
    tx: mpsc::Sender<DataDiffEvent>,
) -> Result<DiffStats, DbError> {
    let left_sql = plan.select_sql(DiffSide::Left, left.engine());
    let right_sql = plan.select_sql(DiffSide::Right, right.engine());
    let left_types = plan.types(DiffSide::Left);
    let right_types = plan.types(DiffSide::Right);

    let left_checksum = checksum_side(left, &left_sql, &left_types, options, cancel, &tx).await?;
    let right_checksum =
        checksum_side(right, &right_sql, &right_types, options, cancel, &tx).await?;
    let equal = left_checksum.matches(&right_checksum);
    let left_count = left_checksum.count;
    let right_count = right_checksum.count;

    let stats = DiffStats {
        mode: DiffMode::Checksum,
        identical_rows: if equal { left_count } else { 0 },
        total_left: left_count,
        total_right: right_count,
        ..DiffStats::default()
    };

    let _ = tx
        .send(DataDiffEvent::Checksum(ChecksumStats {
            left_count,
            right_count,
            equal,
        }))
        .await;
    let _ = tx.send(DataDiffEvent::Finished(stats)).await;
    Ok(stats)
}

async fn checksum_side(
    side: &DataSide,
    sql: &str,
    types: &[CanonicalType],
    options: &DataDiffOptions,
    cancel: &CancellationToken,
    tx: &mpsc::Sender<DataDiffEvent>,
) -> Result<ChecksumAccumulator, DbError> {
    let mut stream = side.stream(sql);
    let mut accumulator = ChecksumAccumulator::default();

    while let Some(values) = stream.next(types, options, cancel).await? {
        check_cancel(cancel)?;
        if tx.is_closed() {
            return Err(DbError::Cancelled);
        }
        let values = normalize_values(values, options);
        accumulator.add(&hash_values(&values));
    }
    Ok(accumulator)
}

/// Reducción conmutativa de los hashes de fila para el modo checksum.
///
/// El XOR por sí solo no distingue multiconjuntos con filas duplicadas (dos
/// copias idénticas se cancelan), por eso se acompaña de una suma con
/// desbordamiento y del recuento de filas.
#[derive(Debug, Default)]
struct ChecksumAccumulator {
    count: u64,
    xor: [u8; 32],
    sum: [u64; 4],
}

impl ChecksumAccumulator {
    fn add(&mut self, hash: &[u8; 32]) {
        self.count += 1;
        for (slot, byte) in self.xor.iter_mut().zip(hash.iter()) {
            *slot ^= *byte;
        }
        for (slot, chunk) in self.sum.iter_mut().zip(hash.as_chunks::<8>().0) {
            *slot = slot.wrapping_add(u64::from_le_bytes(*chunk));
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.count == other.count && self.xor == other.xor && self.sum == other.sum
    }
}

struct ChunkSender {
    tx: mpsc::Sender<DataDiffEvent>,
    buffer: Vec<RowDiff>,
    chunk_size: usize,
}

impl ChunkSender {
    fn new(tx: mpsc::Sender<DataDiffEvent>, chunk_size: usize) -> Self {
        let chunk_size = chunk_size.max(1);
        Self {
            tx,
            buffer: Vec::with_capacity(chunk_size),
            chunk_size,
        }
    }

    async fn push(&mut self, diff: RowDiff) -> Result<bool, DbError> {
        self.buffer.push(diff);
        if self.buffer.len() >= self.chunk_size {
            self.flush().await
        } else {
            Ok(true)
        }
    }

    async fn flush(&mut self) -> Result<bool, DbError> {
        if self.buffer.is_empty() {
            return Ok(true);
        }
        let chunk = std::mem::replace(&mut self.buffer, Vec::with_capacity(self.chunk_size));
        match self.tx.send(DataDiffEvent::Chunk(chunk)).await {
            Ok(()) => Ok(true),
            Err(_) => Ok(false),
        }
    }
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), DbError> {
    if cancel.is_cancelled() {
        Err(DbError::Cancelled)
    } else {
        Ok(())
    }
}

fn normalize_values(values: Vec<CanonicalValue>, options: &DataDiffOptions) -> Vec<CanonicalValue> {
    if options.trim_trailing_spaces {
        values.into_iter().map(trim_trailing).collect()
    } else {
        values
    }
}

fn trim_trailing(value: CanonicalValue) -> CanonicalValue {
    match value {
        CanonicalValue::Text(text) => CanonicalValue::Text(text.trim_end_matches(' ').into()),
        other => other,
    }
}

/// Hash BLAKE3 determinista de una fila canónica.
pub fn hash_values(values: &[CanonicalValue]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for value in values {
        hash_value(&mut hasher, value);
    }
    *hasher.finalize().as_bytes()
}

fn hash_value(hasher: &mut blake3::Hasher, value: &CanonicalValue) {
    match value {
        CanonicalValue::Null => {
            hasher.update(&[0]);
        }
        CanonicalValue::Bool(value) => {
            hasher.update(&[1, u8::from(*value)]);
        }
        CanonicalValue::Int(value) => {
            hasher.update(&[2]);
            hasher.update(&value.to_le_bytes());
        }
        CanonicalValue::Decimal(value) => {
            let text = value.to_string();
            hasher.update(&[3]);
            hasher.update(&(text.len() as u64).to_le_bytes());
            hasher.update(text.as_bytes());
        }
        CanonicalValue::FloatBits(value) => {
            hasher.update(&[4]);
            hasher.update(&value.to_le_bytes());
        }
        CanonicalValue::Text(value) => {
            hasher.update(&[5]);
            hasher.update(&(value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        }
        CanonicalValue::Bytes(value) => {
            hasher.update(&[6]);
            hasher.update(&(value.len() as u64).to_le_bytes());
            hasher.update(value);
        }
        CanonicalValue::LargeBlob { byte_len, hash } => {
            hasher.update(&[7]);
            hasher.update(&byte_len.to_le_bytes());
            hasher.update(hash);
        }
        CanonicalValue::TimestampMicros(value) => {
            hasher.update(&[8]);
            hasher.update(&value.to_le_bytes());
        }
    }
}

fn canonical_text(value: String) -> CanonicalValue {
    CanonicalValue::Text(value.into_boxed_str())
}

fn canonical_blob(value: Vec<u8>, options: &DataDiffOptions) -> CanonicalValue {
    let byte_len = value.len() as u64;
    if byte_len > options.blob_threshold as u64 {
        let hash = *blake3::hash(&value).as_bytes();
        CanonicalValue::LargeBlob { byte_len, hash }
    } else {
        CanonicalValue::Bytes(value.into_boxed_slice())
    }
}

fn canonical_decimal(value: BigDecimal) -> CanonicalValue {
    CanonicalValue::Decimal(value.normalized())
}

fn canonical_float(value: f64) -> CanonicalValue {
    CanonicalValue::FloatBits(normalize_f64(value))
}

fn canonical_date(value: NaiveDate) -> CanonicalValue {
    CanonicalValue::TimestampMicros(value.and_time(NaiveTime::MIN).and_utc().timestamp_micros())
}

fn canonical_time(value: NaiveTime) -> CanonicalValue {
    let micros = i64::from(value.num_seconds_from_midnight()) * 1_000_000
        + i64::from(value.nanosecond() / 1_000);
    CanonicalValue::TimestampMicros(micros)
}

fn canonical_datetime(value: NaiveDateTime) -> CanonicalValue {
    CanonicalValue::TimestampMicros(value.and_utc().timestamp_micros())
}

fn canonical_json(value: serde_json::Value) -> CanonicalValue {
    CanonicalValue::Text(sort_json(&value).to_string().into_boxed_str())
}

fn sort_json(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                if let Some(value) = map.get(key.as_str()) {
                    sorted.insert(key.clone(), sort_json(value));
                }
            }
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(sort_json).collect())
        }
        other => other.clone(),
    }
}

fn decimal_from_f64(value: f64) -> Result<BigDecimal, DbError> {
    value.to_string().parse::<BigDecimal>().map_err(|error| {
        DbError::DataDiff(format!("no se pudo convertir {value} a decimal: {error}"))
    })
}

fn decode_postgres_row(
    row: &PgRow,
    types: &[CanonicalType],
    options: &DataDiffOptions,
) -> Result<Vec<CanonicalValue>, DbError> {
    let mut values = Vec::with_capacity(types.len());
    for (index, hint) in types.iter().enumerate() {
        values.push(decode_postgres_value(row, index, hint, options)?);
    }
    Ok(values)
}

fn decode_postgres_value(
    row: &PgRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    let (is_null, name) = {
        let raw = row.try_get_raw(index)?;
        (raw.is_null(), raw.type_info().name().to_ascii_uppercase())
    };
    if is_null {
        return Ok(CanonicalValue::Null);
    }

    match name.as_str() {
        "BOOL" => Ok(CanonicalValue::Bool(row.try_get(index)?)),
        "INT2" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i16, _>(index)?,
        ))),
        "INT4" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i32, _>(index)?,
        ))),
        "INT8" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i64, _>(index)?,
        ))),
        "FLOAT4" => Ok(canonical_float(f64::from(row.try_get::<f32, _>(index)?))),
        "FLOAT8" => Ok(canonical_float(row.try_get::<f64, _>(index)?)),
        "NUMERIC" => Ok(canonical_decimal(row.try_get::<BigDecimal, _>(index)?)),
        "TEXT" | "VARCHAR" | "BPCHAR" | "NAME" | "CITEXT" => {
            Ok(canonical_text(row.try_get::<String, _>(index)?))
        }
        "BYTEA" => Ok(canonical_blob(row.try_get::<Vec<u8>, _>(index)?, options)),
        "DATE" => Ok(canonical_date(row.try_get::<NaiveDate, _>(index)?)),
        "TIME" => Ok(canonical_time(row.try_get::<NaiveTime, _>(index)?)),
        "TIMESTAMP" => Ok(canonical_datetime(row.try_get::<NaiveDateTime, _>(index)?)),
        "TIMESTAMPTZ" => Ok(CanonicalValue::TimestampMicros(
            row.try_get::<DateTime<Utc>, _>(index)?.timestamp_micros(),
        )),
        "UUID" => Ok(CanonicalValue::Text(
            row.try_get::<sqlx::types::Uuid, _>(index)?
                .to_string()
                .into_boxed_str(),
        )),
        "JSON" | "JSONB" => Ok(canonical_json(row.try_get::<serde_json::Value, _>(index)?)),
        _ => decode_postgres_fallback(row, index, hint, options),
    }
}

fn decode_postgres_fallback(
    row: &PgRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    if let Ok(Some(value)) = row.try_get::<Option<String>, _>(index) {
        return Ok(canonical_text(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<Vec<u8>>, _>(index) {
        return Ok(canonical_blob(value, options));
    }
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<f64>, _>(index) {
        return Ok(canonical_float(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<bool>, _>(index) {
        return Ok(CanonicalValue::Bool(value));
    }
    match hint {
        CanonicalType::Json => {
            if let Ok(Some(value)) = row.try_get::<Option<serde_json::Value>, _>(index) {
                return Ok(canonical_json(value));
            }
        }
        CanonicalType::Uuid => {
            if let Ok(Some(value)) = row.try_get::<Option<sqlx::types::Uuid>, _>(index) {
                return Ok(CanonicalValue::Text(value.to_string().into_boxed_str()));
            }
        }
        CanonicalType::Decimal { .. } => {
            if let Ok(Some(value)) = row.try_get::<Option<BigDecimal>, _>(index) {
                return Ok(canonical_decimal(value));
            }
        }
        CanonicalType::Date => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDate>, _>(index) {
                return Ok(canonical_date(value));
            }
        }
        CanonicalType::Time => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveTime>, _>(index) {
                return Ok(canonical_time(value));
            }
        }
        CanonicalType::TimestampUtc => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDateTime>, _>(index) {
                return Ok(canonical_datetime(value));
            }
            if let Ok(Some(value)) = row.try_get::<Option<DateTime<Utc>>, _>(index) {
                return Ok(CanonicalValue::TimestampMicros(value.timestamp_micros()));
            }
        }
        _ => {}
    }
    Err(DbError::DataDiff(format!(
        "no se pudo decodificar el valor de la columna índice {index} (tipo PostgreSQL no soportado)"
    )))
}

fn decode_mysql_row(
    row: &MySqlRow,
    types: &[CanonicalType],
    options: &DataDiffOptions,
) -> Result<Vec<CanonicalValue>, DbError> {
    let mut values = Vec::with_capacity(types.len());
    for (index, hint) in types.iter().enumerate() {
        values.push(decode_mysql_value(row, index, hint, options)?);
    }
    Ok(values)
}

fn decode_mysql_value(
    row: &MySqlRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    let (is_null, name) = {
        let raw = row.try_get_raw(index)?;
        (raw.is_null(), raw.type_info().name().to_ascii_uppercase())
    };
    if is_null {
        return Ok(CanonicalValue::Null);
    }

    match name.as_str() {
        "BOOLEAN" => Ok(CanonicalValue::Bool(row.try_get(index)?)),
        "TINYINT" => {
            let value: i8 = row.try_get(index)?;
            if matches!(hint, CanonicalType::Boolean) {
                Ok(CanonicalValue::Bool(value != 0))
            } else {
                Ok(CanonicalValue::Int(i128::from(value)))
            }
        }
        "TINYINT UNSIGNED" => {
            let value: u8 = row.try_get(index)?;
            if matches!(hint, CanonicalType::Boolean) {
                Ok(CanonicalValue::Bool(value != 0))
            } else {
                Ok(CanonicalValue::Int(i128::from(value)))
            }
        }
        "SMALLINT" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i16, _>(index)?,
        ))),
        "SMALLINT UNSIGNED" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u16, _>(index)?,
        ))),
        "MEDIUMINT" | "INT" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i32, _>(index)?,
        ))),
        "MEDIUMINT UNSIGNED" | "INT UNSIGNED" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u32, _>(index)?,
        ))),
        "BIGINT" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i64, _>(index)?,
        ))),
        "BIGINT UNSIGNED" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u64, _>(index)?,
        ))),
        "YEAR" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u16, _>(index)?,
        ))),
        "FLOAT" => Ok(canonical_float(f64::from(row.try_get::<f32, _>(index)?))),
        "DOUBLE" => Ok(canonical_float(row.try_get::<f64, _>(index)?)),
        "DECIMAL" => Ok(canonical_decimal(row.try_get::<BigDecimal, _>(index)?)),
        "VARCHAR" | "CHAR" | "TEXT" | "TINYTEXT" | "MEDIUMTEXT" | "LONGTEXT" | "ENUM" | "SET" => {
            Ok(canonical_text(row.try_get::<String, _>(index)?))
        }
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" => {
            Ok(canonical_blob(row.try_get::<Vec<u8>, _>(index)?, options))
        }
        "DATE" => Ok(canonical_date(row.try_get::<NaiveDate, _>(index)?)),
        "TIME" => decode_mysql_time(row, index),
        "DATETIME" | "TIMESTAMP" => Ok(CanonicalValue::TimestampMicros(
            row.try_get::<DateTime<Utc>, _>(index)?.timestamp_micros(),
        )),
        "JSON" => Ok(canonical_json(row.try_get::<serde_json::Value, _>(index)?)),
        "BIT" => {
            if matches!(hint, CanonicalType::Boolean) {
                Ok(CanonicalValue::Bool(row.try_get::<bool, _>(index)?))
            } else {
                decode_mysql_fallback(row, index, hint, options)
            }
        }
        _ => decode_mysql_fallback(row, index, hint, options),
    }
}

/// Decodifica `TIME` de MySQL con el rango completo (`-838:59:59` a
/// `838:59:59`), que `chrono::NaiveTime` no puede representar.
fn decode_mysql_time(row: &MySqlRow, index: usize) -> Result<CanonicalValue, DbError> {
    let time = row.try_get::<sqlx::mysql::types::MySqlTime, _>(index)?;
    let micros = (i64::from(time.hours()) * 3_600
        + i64::from(time.minutes()) * 60
        + i64::from(time.seconds()))
        * 1_000_000
        + i64::from(time.microseconds());
    let micros = if time.is_negative() { -micros } else { micros };
    Ok(CanonicalValue::TimestampMicros(micros))
}

fn decode_mysql_fallback(
    row: &MySqlRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    if let Ok(Some(value)) = row.try_get::<Option<String>, _>(index) {
        return Ok(canonical_text(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<Vec<u8>>, _>(index) {
        return Ok(canonical_blob(value, options));
    }
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<u64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<f64>, _>(index) {
        return Ok(canonical_float(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<bool>, _>(index) {
        return Ok(CanonicalValue::Bool(value));
    }
    match hint {
        CanonicalType::Json => {
            if let Ok(Some(value)) = row.try_get::<Option<serde_json::Value>, _>(index) {
                return Ok(canonical_json(value));
            }
        }
        CanonicalType::Uuid => {
            if let Ok(Some(value)) = row.try_get::<Option<sqlx::types::Uuid>, _>(index) {
                return Ok(CanonicalValue::Text(value.to_string().into_boxed_str()));
            }
        }
        CanonicalType::Decimal { .. } => {
            if let Ok(Some(value)) = row.try_get::<Option<BigDecimal>, _>(index) {
                return Ok(canonical_decimal(value));
            }
        }
        CanonicalType::Date => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDate>, _>(index) {
                return Ok(canonical_date(value));
            }
        }
        CanonicalType::Time => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveTime>, _>(index) {
                return Ok(canonical_time(value));
            }
        }
        CanonicalType::TimestampUtc => {
            if let Ok(Some(value)) = row.try_get::<Option<DateTime<Utc>>, _>(index) {
                return Ok(CanonicalValue::TimestampMicros(value.timestamp_micros()));
            }
        }
        _ => {}
    }
    Err(DbError::DataDiff(format!(
        "no se pudo decodificar el valor de la columna índice {index} (tipo MySQL no soportado)"
    )))
}

fn decode_sqlite_row(
    row: &SqliteRow,
    types: &[CanonicalType],
    options: &DataDiffOptions,
) -> Result<Vec<CanonicalValue>, DbError> {
    let mut values = Vec::with_capacity(types.len());
    for (index, hint) in types.iter().enumerate() {
        values.push(decode_sqlite_value(row, index, hint, options)?);
    }
    Ok(values)
}

fn decode_sqlite_value(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    let (is_null, name) = {
        let raw = row.try_get_raw(index)?;
        (raw.is_null(), raw.type_info().name().to_ascii_uppercase())
    };
    if is_null {
        return Ok(CanonicalValue::Null);
    }

    match name.as_str() {
        "NULL" => Ok(CanonicalValue::Null),
        "INTEGER" => decode_sqlite_integer(row, index, hint),
        "REAL" => decode_sqlite_float(row, index, hint),
        "TEXT" => decode_sqlite_text(row, index, hint),
        "BLOB" => Ok(canonical_blob(row.try_get::<Vec<u8>, _>(index)?, options)),
        _ => decode_sqlite_fallback(row, index, hint, options),
    }
}

fn decode_sqlite_integer(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
) -> Result<CanonicalValue, DbError> {
    let value: i64 = row.try_get(index)?;
    match hint {
        CanonicalType::Boolean => Ok(CanonicalValue::Bool(value != 0)),
        CanonicalType::Decimal { .. } => Ok(canonical_decimal(BigDecimal::from(value))),
        _ => Ok(CanonicalValue::Int(i128::from(value))),
    }
}

fn decode_sqlite_float(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
) -> Result<CanonicalValue, DbError> {
    let value: f64 = row.try_get(index)?;
    match hint {
        CanonicalType::Boolean => Ok(CanonicalValue::Bool(value != 0.0)),
        CanonicalType::Decimal { .. } => Ok(canonical_decimal(decimal_from_f64(value)?)),
        CanonicalType::Float32 => Ok(canonical_float(f64::from(value as f32))),
        _ => Ok(canonical_float(value)),
    }
}

fn decode_sqlite_text(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
) -> Result<CanonicalValue, DbError> {
    let text: String = row.try_get(index)?;
    match hint {
        CanonicalType::Json => {
            let value = serde_json::from_str(&text).map_err(|error| {
                DbError::DataDiff(format!(
                    "JSON inválido en la columna índice {index}: {error}"
                ))
            })?;
            Ok(canonical_json(value))
        }
        CanonicalType::Uuid => {
            let value = sqlx::types::Uuid::parse_str(&text).map_err(|error| {
                DbError::DataDiff(format!(
                    "UUID inválido en la columna índice {index}: {error}"
                ))
            })?;
            Ok(CanonicalValue::Text(value.to_string().into_boxed_str()))
        }
        CanonicalType::Date => {
            if let Ok(value) = NaiveDate::parse_from_str(&text, "%Y-%m-%d") {
                return Ok(canonical_date(value));
            }
            match parse_sqlite_datetime(&text) {
                Some(value) => Ok(canonical_date(value.date())),
                None => Err(DbError::DataDiff(format!(
                    "fecha inválida en la columna índice {index}: {text}"
                ))),
            }
        }
        CanonicalType::Time => {
            if let Ok(value) = NaiveTime::parse_from_str(&text, "%H:%M:%S%.f") {
                return Ok(canonical_time(value));
            }
            match parse_sqlite_datetime(&text) {
                Some(value) => Ok(canonical_time(value.time())),
                None => Err(DbError::DataDiff(format!(
                    "hora inválida en la columna índice {index}: {text}"
                ))),
            }
        }
        CanonicalType::TimestampUtc => match parse_sqlite_datetime(&text) {
            Some(value) => Ok(canonical_datetime(value)),
            None => Err(DbError::DataDiff(format!(
                "fecha/hora inválida en la columna índice {index}: {text}"
            ))),
        },
        CanonicalType::Decimal { .. } => {
            let value = text.parse::<BigDecimal>().map_err(|error| {
                DbError::DataDiff(format!(
                    "decimal inválido en la columna índice {index}: {error}"
                ))
            })?;
            Ok(canonical_decimal(value))
        }
        _ => Ok(canonical_text(text)),
    }
}

fn parse_sqlite_datetime(value: &str) -> Option<NaiveDateTime> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Some(parsed.naive_utc());
    }
    const FORMATS: [&str; 4] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
    ];
    for format in FORMATS {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, format) {
            return Some(parsed);
        }
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .map(|date| date.and_time(NaiveTime::MIN))
}

fn decode_sqlite_fallback(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<f64>, _>(index) {
        return Ok(canonical_float(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<String>, _>(index) {
        return Ok(canonical_text(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<Vec<u8>>, _>(index) {
        return Ok(canonical_blob(value, options));
    }
    if let Ok(Some(value)) = row.try_get::<Option<bool>, _>(index) {
        return Ok(CanonicalValue::Bool(value));
    }
    match hint {
        CanonicalType::Json => {
            if let Ok(Some(value)) = row.try_get::<Option<serde_json::Value>, _>(index) {
                return Ok(canonical_json(value));
            }
        }
        CanonicalType::Uuid => {
            if let Ok(Some(value)) = row.try_get::<Option<sqlx::types::Uuid>, _>(index) {
                return Ok(CanonicalValue::Text(value.to_string().into_boxed_str()));
            }
        }
        CanonicalType::Date => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDate>, _>(index) {
                return Ok(canonical_date(value));
            }
        }
        CanonicalType::Time => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveTime>, _>(index) {
                return Ok(canonical_time(value));
            }
        }
        CanonicalType::TimestampUtc => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDateTime>, _>(index) {
                return Ok(canonical_datetime(value));
            }
        }
        _ => {}
    }
    Err(DbError::DataDiff(format!(
        "no se pudo decodificar el valor de la columna índice {index} (tipo SQLite no soportado)"
    )))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;
    use crate::db::introspect::sqlite::SqliteIntrospector;
    use crate::db::SchemaIntrospector;

    static NEXT_DB: AtomicU64 = AtomicU64::new(0);

    struct TempDb {
        path: PathBuf,
        pool: SqlitePool,
    }

    impl TempDb {
        async fn new(label: &str) -> Self {
            let id = NEXT_DB.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "mirror-mirror-data-diff-{}-{label}-{id}.sqlite",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&path);
            let options = SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true);
            let pool = SqlitePoolOptions::new()
                .max_connections(4)
                .connect_with(options)
                .await
                .expect("abrir SQLite de prueba");
            Self { path, pool }
        }

        async fn exec(&self, sql: &str) {
            sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
                .execute(&self.pool)
                .await
                .expect("ejecutar SQL de prueba");
        }

        async fn close(self) {
            self.pool.close().await;
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
            let _ = std::fs::remove_file(self.path.with_extension("sqlite-wal"));
            let _ = std::fs::remove_file(self.path.with_extension("sqlite-shm"));
        }
    }

    async fn table(db: &TempDb, name: &str) -> Table {
        let introspector = SqliteIntrospector::from_pool(db.pool.clone());
        let meta = introspector
            .introspect_schema("main", &CancellationToken::new())
            .await
            .expect("introspección SQLite");
        meta.tables
            .get(name)
            .cloned()
            .expect("tabla introspeccionada")
    }

    #[derive(Default)]
    struct Collected {
        stats: Option<DiffStats>,
        checksum: Option<ChecksumStats>,
        left_only: u64,
        right_only: u64,
        modified: u64,
        chunks: usize,
        max_chunk: usize,
        samples: Vec<RowDiff>,
    }

    async fn collect_diff(
        left: &TempDb,
        right: &TempDb,
        table_name: &str,
        options: DataDiffOptions,
    ) -> (Result<DiffStats, DbError>, Collected) {
        let left_table = table(left, table_name).await;
        let right_table = table(right, table_name).await;
        let plan = build_plan("main", &left_table, "main", &right_table, options)
            .expect("construir plan de datos");
        let (mut rx, handle) = spawn_data_diff(
            DataSide::Sqlite(left.pool.clone()),
            DataSide::Sqlite(right.pool.clone()),
            plan,
            CancellationToken::new(),
        );

        let mut collected = Collected::default();
        while let Some(event) = rx.recv().await {
            match event {
                DataDiffEvent::Chunk(chunk) => {
                    collected.chunks += 1;
                    collected.max_chunk = collected.max_chunk.max(chunk.len());
                    for diff in chunk {
                        match &diff {
                            RowDiff::LeftOnly(_) => collected.left_only += 1,
                            RowDiff::RightOnly(_) => collected.right_only += 1,
                            RowDiff::Modified { .. } => collected.modified += 1,
                        }
                        if collected.samples.len() < 4 {
                            collected.samples.push(diff);
                        }
                    }
                }
                DataDiffEvent::Checksum(stats) => collected.checksum = Some(stats),
                DataDiffEvent::Finished(stats) => collected.stats = Some(stats),
            }
        }

        let result = handle.await.expect("tarea de data diff");
        (result, collected)
    }

    fn modified_sample(samples: &[RowDiff]) -> Option<(&[CanonicalValue], &[u16])> {
        samples.iter().find_map(|diff| match diff {
            RowDiff::Modified { pk, diff_cols, .. } => Some((pk.as_ref(), diff_cols.as_slice())),
            _ => None,
        })
    }

    #[tokio::test]
    async fn plan_proyecta_interseccion_y_excluye_columnas() {
        let left = TempDb::new("plan-left").await;
        let right = TempDb::new("plan-right").await;
        left.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, nombre TEXT, solo_izquierda TEXT);")
            .await;
        right
            .exec("CREATE TABLE t (id INTEGER PRIMARY KEY, nombre TEXT, solo_derecha INTEGER);")
            .await;

        let plan = build_plan(
            "main",
            &table(&left, "t").await,
            "main",
            &table(&right, "t").await,
            DataDiffOptions::default(),
        )
        .expect("plan");

        assert_eq!(plan.mode, DiffMode::Merge);
        assert_eq!(plan.key.len(), 1);
        assert_eq!(plan.key[0].name, "id");
        assert_eq!(
            plan.columns
                .iter()
                .map(|column| column.name.as_str())
                .collect::<Vec<_>>(),
            vec!["id", "nombre"]
        );
        assert_eq!(plan.excluded_left, vec!["solo_izquierda"]);
        assert_eq!(plan.excluded_right, vec!["solo_derecha"]);

        let sql = plan.select_sql(DiffSide::Left, DbEngine::Sqlite);
        assert!(sql.contains(r#""main"."t""#));
        assert!(sql.contains(r#"ORDER BY "id" ASC"#));

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn plan_usa_unique_not_null_y_checksum_si_es_nullable() {
        let left = TempDb::new("unique-left").await;
        let right = TempDb::new("unique-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE u_not_null (id INTEGER, email TEXT NOT NULL, UNIQUE(email));")
                .await;
            db.exec("CREATE TABLE u_nullable (id INTEGER, email TEXT, UNIQUE(email));")
                .await;
        }

        let not_null = build_plan(
            "main",
            &table(&left, "u_not_null").await,
            "main",
            &table(&right, "u_not_null").await,
            DataDiffOptions::default(),
        )
        .expect("plan not null");
        assert_eq!(not_null.mode, DiffMode::Merge);
        assert_eq!(not_null.key[0].name, "email");

        let nullable = build_plan(
            "main",
            &table(&left, "u_nullable").await,
            "main",
            &table(&right, "u_nullable").await,
            DataDiffOptions::default(),
        )
        .expect("plan nullable");
        assert_eq!(nullable.mode, DiffMode::Checksum);
        assert!(nullable.key.is_empty());

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn sql_de_orden_fuerza_collation_binaria_en_claves_de_texto() {
        let left = TempDb::new("collation-left").await;
        let right = TempDb::new("collation-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE code (code TEXT PRIMARY KEY, valor TEXT);")
                .await;
        }

        let plan = build_plan(
            "main",
            &table(&left, "code").await,
            "main",
            &table(&right, "code").await,
            DataDiffOptions::default(),
        )
        .expect("plan");

        let pg = plan.select_sql(DiffSide::Left, DbEngine::Postgres);
        assert!(pg.contains(r#""code" COLLATE "C" ASC"#));
        let mysql = plan.select_sql(DiffSide::Left, DbEngine::MySql);
        assert!(mysql.contains("BINARY `code` ASC"));
        assert!(mysql.contains("`main`.`code`"));
        let sqlite = plan.select_sql(DiffSide::Left, DbEngine::Sqlite);
        assert!(sqlite.contains(r#""code" COLLATE BINARY ASC"#));

        left.close().await;
        right.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn diff_250k_filas_es_exacto_y_por_chunks() {
        let left = TempDb::new("250k-left").await;
        let right = TempDb::new("250k-right").await;
        let create = "CREATE TABLE items (\
            id INTEGER PRIMARY KEY, name TEXT NOT NULL, amount REAL, note TEXT);";
        let seed = "WITH RECURSIVE seq(x) AS (\
                SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 250000\
            ) \
            INSERT INTO items (id, name, amount, note) \
            SELECT x, 'item-' || x, x * 1.5, \
                CASE WHEN x % 7 = 0 THEN 'nota' ELSE NULL END \
            FROM seq;";
        left.exec(create).await;
        right.exec(create).await;
        left.exec(seed).await;
        right.exec(seed).await;

        right.exec("DELETE FROM items WHERE id % 2500 = 0;").await;
        right
            .exec("UPDATE items SET amount = amount + 1 WHERE id % 2500 = 1;")
            .await;
        right
            .exec(
                "WITH RECURSIVE seq(x) AS (\
                    SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 100\
                 ) \
                 INSERT INTO items (id, name, amount, note) \
                 SELECT 250000 + x, 'nuevo-' || x, x * 1.0, NULL FROM seq;",
            )
            .await;

        let (result, collected) = collect_diff(
            &left,
            &right,
            "items",
            DataDiffOptions {
                chunk_size: 128,
                channel_capacity: 16,
                ..DataDiffOptions::default()
            },
        )
        .await;

        let stats = result.expect("data diff");
        assert_eq!(stats.mode, DiffMode::Merge);
        assert_eq!(stats.identical_rows, 249_800);
        assert_eq!(stats.left_only, 100);
        assert_eq!(stats.right_only, 100);
        assert_eq!(stats.modified, 100);
        assert_eq!(stats.total_left, 250_000);
        assert_eq!(stats.total_right, 250_000);
        assert_eq!(collected.left_only, 100);
        assert_eq!(collected.right_only, 100);
        assert_eq!(collected.modified, 100);
        assert_eq!(collected.stats, Some(stats));
        assert!(collected.chunks > 0);
        assert!(collected.max_chunk <= 128);

        let (pk, diff_cols) = modified_sample(&collected.samples).expect("muestra modificada");
        assert_eq!(pk, &[CanonicalValue::Int(1)]);
        assert_eq!(diff_cols, &[2]);

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn diff_con_pk_compuesta() {
        let left = TempDb::new("pk-left").await;
        let right = TempDb::new("pk-right").await;
        let create = "CREATE TABLE members (\
            tenant_id INTEGER NOT NULL, user_id INTEGER NOT NULL, nombre TEXT, \
            PRIMARY KEY (tenant_id, user_id));";
        left.exec(create).await;
        right.exec(create).await;
        left.exec(
            "INSERT INTO members VALUES \
             (1, 1, 'a'), (1, 2, 'b'), (2, 1, 'c');",
        )
        .await;
        right
            .exec(
                "INSERT INTO members VALUES \
                 (1, 1, 'a'), (1, 2, 'B'), (2, 2, 'd');",
            )
            .await;

        let (result, collected) =
            collect_diff(&left, &right, "members", DataDiffOptions::default()).await;
        let stats = result.expect("data diff");
        assert_eq!(stats.identical_rows, 1);
        assert_eq!(stats.modified, 1);
        assert_eq!(stats.left_only, 1);
        assert_eq!(stats.right_only, 1);

        let (pk, diff_cols) = modified_sample(&collected.samples).expect("muestra modificada");
        assert_eq!(pk, &[CanonicalValue::Int(1), CanonicalValue::Int(2)]);
        assert_eq!(diff_cols, &[2]);

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn modo_checksum_detecta_igualdad_y_cambio() {
        let left = TempDb::new("checksum-left").await;
        let right = TempDb::new("checksum-right").await;
        let create = "CREATE TABLE logs (mensaje TEXT, nivel INTEGER);";
        let seed = "WITH RECURSIVE seq(x) AS (\
                SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 100\
            ) \
            INSERT INTO logs SELECT 'm-' || x, x % 5 FROM seq;";
        left.exec(create).await;
        right.exec(create).await;
        left.exec(seed).await;
        right.exec(seed).await;

        let (result, collected) =
            collect_diff(&left, &right, "logs", DataDiffOptions::default()).await;
        let stats = result.expect("checksum");
        assert_eq!(stats.mode, DiffMode::Checksum);
        assert_eq!(stats.identical_rows, 100);
        assert_eq!(stats.total_left, 100);
        assert_eq!(stats.total_right, 100);
        assert_eq!(
            collected.checksum,
            Some(ChecksumStats {
                left_count: 100,
                right_count: 100,
                equal: true,
            })
        );

        right
            .exec("UPDATE logs SET nivel = 99 WHERE mensaje = 'm-50';")
            .await;
        let (result, collected) =
            collect_diff(&left, &right, "logs", DataDiffOptions::default()).await;
        let stats = result.expect("checksum cambiado");
        assert_eq!(stats.mode, DiffMode::Checksum);
        assert_eq!(stats.identical_rows, 0);
        assert_eq!(
            collected.checksum,
            Some(ChecksumStats {
                left_count: 100,
                right_count: 100,
                equal: false,
            })
        );

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn checksum_no_confunde_duplicados_y_respeta_el_recorte() {
        let left = TempDb::new("checksum-dup-left").await;
        let right = TempDb::new("checksum-dup-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE logs (mensaje TEXT);").await;
        }
        left.exec("INSERT INTO logs VALUES ('a'), ('a');").await;
        right.exec("INSERT INTO logs VALUES ('b'), ('b');").await;

        // El XOR de dos hashes idénticos se anula en ambos lados; la suma y el
        // recuento deben impedir el falso positivo.
        let (result, collected) =
            collect_diff(&left, &right, "logs", DataDiffOptions::default()).await;
        let stats = result.expect("checksum duplicado");
        assert_eq!(stats.identical_rows, 0);
        assert_eq!(collected.checksum.map(|stats| stats.equal), Some(false));

        // Con recorte, 'a' y 'a ' son iguales también en modo checksum.
        left.exec("DELETE FROM logs;").await;
        right.exec("DELETE FROM logs;").await;
        left.exec("INSERT INTO logs VALUES ('a'), ('a');").await;
        right.exec("INSERT INTO logs VALUES ('a '), ('a ');").await;
        let (result, collected) = collect_diff(
            &left,
            &right,
            "logs",
            DataDiffOptions {
                trim_trailing_spaces: true,
                ..DataDiffOptions::default()
            },
        )
        .await;
        let stats = result.expect("checksum con recorte");
        assert_eq!(stats.identical_rows, 2);
        assert_eq!(collected.checksum.map(|stats| stats.equal), Some(true));

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn recorta_espacios_finales_opcionalmente() {
        let left = TempDb::new("trim-left").await;
        let right = TempDb::new("trim-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, valor TEXT);")
                .await;
        }
        left.exec("INSERT INTO t VALUES (1, 'a');").await;
        right.exec("INSERT INTO t VALUES (1, 'a ');").await;

        let (result, _) = collect_diff(
            &left,
            &right,
            "t",
            DataDiffOptions {
                trim_trailing_spaces: true,
                ..DataDiffOptions::default()
            },
        )
        .await;
        let stats = result.expect("diff con trim");
        assert_eq!(stats.identical_rows, 1);
        assert_eq!(stats.modified, 0);

        let (result, collected) =
            collect_diff(&left, &right, "t", DataDiffOptions::default()).await;
        let stats = result.expect("diff sin trim");
        assert_eq!(stats.identical_rows, 0);
        assert_eq!(stats.modified, 1);
        let (_, diff_cols) = modified_sample(&collected.samples).expect("muestra modificada");
        assert_eq!(diff_cols, &[1]);

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn clave_duplicada_produce_sort_order_violation() {
        let left = TempDb::new("sort-left").await;
        let right = TempDb::new("sort-right").await;
        for db in [&left, &right] {
            // Sin PRIMARY KEY ni UNIQUE: se usa la clave manual, que tiene
            // duplicados y debe abortar el merge.
            db.exec("CREATE TABLE t (id INTEGER, grp TEXT NOT NULL);")
                .await;
            db.exec("INSERT INTO t VALUES (1, 'a'), (2, 'a'), (3, 'b');")
                .await;
        }

        let (result, _) = collect_diff(
            &left,
            &right,
            "t",
            DataDiffOptions {
                key_columns: Some(vec!["grp".to_string()]),
                ..DataDiffOptions::default()
            },
        )
        .await;

        match result {
            Err(DbError::SortOrderViolation { table }) => assert_eq!(table, "t"),
            other => panic!("se esperaba SortOrderViolation, se obtuvo {other:?}"),
        }

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn la_clave_primaria_tiene_prioridad_sobre_la_manual() {
        let left = TempDb::new("priority-left").await;
        let right = TempDb::new("priority-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, grp TEXT NOT NULL);")
                .await;
        }

        let plan = build_plan(
            "main",
            &table(&left, "t").await,
            "main",
            &table(&right, "t").await,
            DataDiffOptions {
                key_columns: Some(vec!["grp".to_string()]),
                ..DataDiffOptions::default()
            },
        )
        .expect("plan");

        assert_eq!(plan.mode, DiffMode::Merge);
        assert_eq!(plan.key.len(), 1);
        assert_eq!(plan.key[0].name, "id");

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn tipos_de_clave_incompatibles_caen_a_checksum() {
        let left = TempDb::new("family-left").await;
        let right = TempDb::new("family-right").await;
        left.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, valor TEXT);")
            .await;
        right
            .exec("CREATE TABLE t (id TEXT PRIMARY KEY, valor TEXT);")
            .await;

        let plan = build_plan(
            "main",
            &table(&left, "t").await,
            "main",
            &table(&right, "t").await,
            DataDiffOptions::default(),
        )
        .expect("plan");

        assert_eq!(plan.mode, DiffMode::Checksum);
        assert!(plan.key.is_empty());

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn indice_unico_parcial_no_se_usa_como_clave() {
        let left = TempDb::new("partial-left").await;
        let right = TempDb::new("partial-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE t (code TEXT NOT NULL, activo INTEGER NOT NULL);")
                .await;
            db.exec("CREATE UNIQUE INDEX ux_code ON t(code) WHERE activo = 1;")
                .await;
        }

        let plan = build_plan(
            "main",
            &table(&left, "t").await,
            "main",
            &table(&right, "t").await,
            DataDiffOptions::default(),
        )
        .expect("plan");

        // Un UNIQUE parcial no garantiza unicidad global: no sirve para el
        // merge-join.
        assert_eq!(plan.mode, DiffMode::Checksum);
        assert!(plan.key.is_empty());

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn tablas_vacias_emiten_todo_desde_el_lado_opuesto() {
        let left = TempDb::new("empty-left").await;
        let right = TempDb::new("empty-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, valor TEXT);")
                .await;
        }
        right
            .exec("INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c');")
            .await;

        let (result, collected) =
            collect_diff(&left, &right, "t", DataDiffOptions::default()).await;
        let stats = result.expect("diff con izquierda vacía");
        assert_eq!(stats.identical_rows, 0);
        assert_eq!(stats.left_only, 0);
        assert_eq!(stats.right_only, 3);
        assert_eq!(stats.total_left, 0);
        assert_eq!(stats.total_right, 3);
        assert_eq!(collected.right_only, 3);

        right.exec("DELETE FROM t;").await;
        left.exec("INSERT INTO t VALUES (1, 'a'), (2, 'b');").await;

        let (result, collected) =
            collect_diff(&left, &right, "t", DataDiffOptions::default()).await;
        let stats = result.expect("diff con derecha vacía");
        assert_eq!(stats.left_only, 2);
        assert_eq!(stats.right_only, 0);
        assert_eq!(stats.total_left, 2);
        assert_eq!(stats.total_right, 0);
        assert_eq!(collected.left_only, 2);

        left.close().await;
        right.close().await;
    }

    #[tokio::test]
    async fn la_cancelacion_cooperativa_detiene_el_diff() {
        let left = TempDb::new("cancel-left").await;
        let right = TempDb::new("cancel-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, valor TEXT);")
                .await;
            db.exec(
                "WITH RECURSIVE seq(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 500) \
                 INSERT INTO t SELECT x, 'v-' || x FROM seq;",
            )
            .await;
        }

        let plan = build_plan(
            "main",
            &table(&left, "t").await,
            "main",
            &table(&right, "t").await,
            DataDiffOptions::default(),
        )
        .expect("plan");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (mut rx, handle) = spawn_data_diff(
            DataSide::Sqlite(left.pool.clone()),
            DataSide::Sqlite(right.pool.clone()),
            plan,
            cancel,
        );
        while rx.recv().await.is_some() {}

        match handle.await.expect("tarea de cancelación") {
            Err(DbError::Cancelled) => {}
            other => panic!("se esperaba Cancelled, se obtuvo {other:?}"),
        }

        left.close().await;
        right.close().await;
    }

    #[test]
    fn order_clause_pone_null_primero_y_collation_solo_en_texto() {
        let key = KeyColumn {
            name: "k".to_string(),
            left_type: CanonicalType::Text,
            right_type: CanonicalType::Uuid,
            nullable: true,
        };

        assert_eq!(
            key.order_clause(DbEngine::Postgres, DiffSide::Left),
            r#"("k" IS NULL) DESC, "k" COLLATE "C" ASC"#
        );
        // UUID no es collatable en PostgreSQL: no debe llevar COLLATE.
        assert_eq!(
            key.order_clause(DbEngine::Postgres, DiffSide::Right),
            r#"("k" IS NULL) DESC, "k" ASC"#
        );
        assert_eq!(
            key.order_clause(DbEngine::MySql, DiffSide::Left),
            "(`k` IS NULL) DESC, BINARY `k` ASC"
        );
        assert_eq!(
            key.order_clause(DbEngine::Sqlite, DiffSide::Left),
            r#"("k" IS NULL) DESC, "k" COLLATE BINARY ASC"#
        );
    }

    #[tokio::test]
    async fn blob_grande_se_resume_como_large_blob() {
        let left = TempDb::new("blob-left").await;
        let right = TempDb::new("blob-right").await;
        for db in [&left, &right] {
            db.exec("CREATE TABLE b (id INTEGER PRIMARY KEY, data BLOB);")
                .await;
        }
        left.exec("INSERT INTO b VALUES (1, zeroblob(70000));")
            .await;
        right
            .exec("INSERT INTO b VALUES (1, zeroblob(70001));")
            .await;

        let (result, collected) =
            collect_diff(&left, &right, "b", DataDiffOptions::default()).await;
        let stats = result.expect("diff de blobs");
        assert_eq!(stats.modified, 1);
        assert_eq!(collected.samples.len(), 1);

        match &collected.samples[0] {
            RowDiff::Modified { left, right, .. } => {
                assert!(matches!(
                    left.values[1],
                    CanonicalValue::LargeBlob {
                        byte_len: 70_000,
                        ..
                    }
                ));
                assert!(matches!(
                    right.values[1],
                    CanonicalValue::LargeBlob {
                        byte_len: 70_001,
                        ..
                    }
                ));
            }
            other => panic!("se esperaba una fila modificada, se obtuvo {other:?}"),
        }

        left.close().await;
        right.close().await;
    }

    #[test]
    fn hash_normaliza_decimales_y_floats() {
        let a =
            CanonicalValue::Decimal("10.50".parse::<BigDecimal>().expect("decimal").normalized());
        let b =
            CanonicalValue::Decimal("10.5".parse::<BigDecimal>().expect("decimal").normalized());
        assert_eq!(hash_values(&[a]), hash_values(&[b]));
        assert_eq!(normalize_f64(-0.0), normalize_f64(0.0));
        assert_eq!(normalize_f64(f64::NAN), 0x7ff8_0000_0000_0000);
    }
}
