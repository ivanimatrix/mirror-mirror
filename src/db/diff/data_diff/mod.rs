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
//!
//! El módulo se divide en `plan` (selección de columnas y clave), `checksum`
//! (hashes y reducción sin orden), `decode` (decodificación de filas) y
//! `stream` (canales, merge-join y emisión de eventos).

use sqlx::mysql::MySqlPool;
use sqlx::postgres::PgPool;
use sqlx::sqlite::SqlitePool;
use tokio_util::sync::CancellationToken;

use crate::db::model::{quote_ident as quote_ident_sql, CanonicalType, CanonicalValue};
use crate::db::{DbEngine, DbError};

mod checksum;
mod decode;
mod plan;
mod stream;

#[cfg(test)]
mod tests;

pub use checksum::{hash_values, ChecksumStats};
pub use plan::build_plan;
pub use stream::{data_diff_channel, run_data_diff, spawn_data_diff};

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

fn check_cancel(cancel: &CancellationToken) -> Result<(), DbError> {
    if cancel.is_cancelled() {
        Err(DbError::Cancelled)
    } else {
        Ok(())
    }
}
