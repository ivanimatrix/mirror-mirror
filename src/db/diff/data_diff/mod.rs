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

use bigdecimal::BigDecimal;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use sqlx::mysql::MySqlPool;
use sqlx::postgres::PgPool;
use sqlx::sqlite::SqlitePool;
use tokio_util::sync::CancellationToken;

use crate::db::model::{quote_ident as quote_ident_sql, CanonicalType, CanonicalValue};
use crate::db::{DbEngine, DbError};

mod checksum;
mod codec;
mod decode;
mod exact;
mod plan;
mod store;
mod stream;

#[cfg(test)]
mod tests;

pub use checksum::{hash_values, ChecksumStats};
pub use exact::run_exact;
pub use plan::build_plan;
pub use store::{DiffStore, StoreFilter};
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
    /// Comparación exacta de multiconjuntos mediante SQLite temporal.
    Exact,
}

/// Estrategia cuando no hay clave única.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeylessMode {
    /// Multiconjunto exacto (ordenamiento externo en SQLite).
    #[default]
    Exact,
    /// Checksum probabilístico de memoria constante.
    Checksum,
}

impl KeylessMode {
    pub fn label(self) -> &'static str {
        match self {
            KeylessMode::Exact => crate::i18n::tr("exacta (multiconjunto)"),
            KeylessMode::Checksum => crate::i18n::tr("checksum (probabilística)"),
        }
    }
}

/// Tratamiento de columnas BLOB durante la comparación.
///
/// El valor por defecto compara el contenido de los BLOB pequeños y usa
/// longitud + BLAKE3 para los grandes, de modo que dos BLOB distintos nunca se
/// presentan como iguales. Los demás modos son explícitos: el usuario acepta
/// la pérdida de precisión (tamaño) o el coste de memoria (contenido).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlobMode {
    /// Excluye las columnas BLOB de la proyección: no se comparan ni se
    /// sincronizan, y la interfaz lo advierte.
    Exclude,
    /// Compara únicamente la longitud de los BLOB grandes. El contenido no se
    /// compara y la interfaz lo marca en cada celda.
    Size,
    /// Compara longitud + hash BLAKE3 de los BLOB grandes (por defecto).
    #[default]
    Hash,
    /// Compara el contenido completo, sin umbral. Puede consumir mucha RAM.
    Full,
}

impl BlobMode {
    pub fn label(self) -> &'static str {
        match self {
            BlobMode::Exclude => crate::i18n::tr("excluir"),
            BlobMode::Size => crate::i18n::tr("solo tamaño"),
            BlobMode::Hash => crate::i18n::tr("hash (recomendado)"),
            BlobMode::Full => crate::i18n::tr("contenido completo"),
        }
    }

    /// Descripción para la interfaz y las advertencias del script.
    pub fn description(self) -> &'static str {
        match self {
            BlobMode::Exclude => {
                crate::i18n::tr("Los BLOB no se leen ni se comparan: tampoco se sincronizan. Las columnas BLOB quedan fuera del diff.")
            }
            BlobMode::Size => {
                crate::i18n::tr("Solo se compara la longitud: dos BLOB del mismo tamaño se consideran iguales aunque su contenido difiera.")
            }
            BlobMode::Hash => {
                crate::i18n::tr("BLOB pequeños por contenido y grandes por longitud + BLAKE3. El contenido de los grandes no se muestra ni se sincroniza.")
            }
            BlobMode::Full => {
                crate::i18n::tr("Se lee y compara el contenido completo, también en DML. Puede consumir mucha memoria con BLOB grandes.")
            }
        }
    }
}

/// Operador de filtro por lado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterOperator {
    #[default]
    Eq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    Like,
    IsNull,
    IsNotNull,
}

impl FilterOperator {
    pub fn label(self) -> &'static str {
        match self {
            FilterOperator::Eq => "=",
            FilterOperator::NotEq => "!=",
            FilterOperator::Less => "<",
            FilterOperator::LessEq => "<=",
            FilterOperator::Greater => ">",
            FilterOperator::GreaterEq => ">=",
            FilterOperator::Like => "LIKE",
            FilterOperator::IsNull => "IS NULL",
            FilterOperator::IsNotNull => "IS NOT NULL",
        }
    }

    fn needs_value(self) -> bool {
        !matches!(self, FilterOperator::IsNull | FilterOperator::IsNotNull)
    }

    fn sql(self) -> &'static str {
        match self {
            FilterOperator::Eq => "=",
            FilterOperator::NotEq => "<>",
            FilterOperator::Less => "<",
            FilterOperator::LessEq => "<=",
            FilterOperator::Greater => ">",
            FilterOperator::GreaterEq => ">=",
            FilterOperator::Like => "LIKE",
            FilterOperator::IsNull => "IS NULL",
            FilterOperator::IsNotNull => "IS NOT NULL",
        }
    }
}

/// Condición estructurada introducida por el usuario.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterCondition {
    pub column: String,
    pub operator: FilterOperator,
    /// Valor como texto; se convierte al tipo de la columna antes de enlazarlo.
    pub value: Option<String>,
}

/// Valor ya convertido al tipo de la columna, listo para enlazar como parámetro.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterValue {
    Null,
    Bool(bool),
    Int(i64),
    Decimal(BigDecimal),
    Float(f64),
    Text(String),
    Date(NaiveDate),
    Time(NaiveTime),
    DateTime(NaiveDateTime),
    Uuid(sqlx::types::Uuid),
    Json(String),
}

impl Eq for FilterValue {}

/// Filtro resuelto contra el tipo real de la columna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFilter {
    pub column: String,
    pub operator: FilterOperator,
    pub value: Option<FilterValue>,
}

/// Consultas SQL independientes para cada lado (`SELECT` frente a `SELECT`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomQueries {
    pub left: Option<String>,
    pub right: Option<String>,
}

/// Opciones configurables del motor de datos.
#[derive(Debug, Clone)]
pub struct DataDiffOptions {
    /// Ignora espacios finales en valores de texto (`CHAR(N)` vs `VARCHAR(N)`).
    pub trim_trailing_spaces: bool,
    /// Estrategia para tablas sin clave única.
    pub keyless_mode: KeylessMode,
    /// Tratamiento de las columnas BLOB.
    pub blob_mode: BlobMode,
    /// Los BLOB mayores que este tamaño se resumen (hash o tamaño) en lugar de
    /// conservar el contenido completo.
    pub blob_threshold: usize,
    /// Filas máximas por lote emitido.
    pub chunk_size: usize,
    /// Capacidad del canal de resultados.
    pub channel_capacity: usize,
    /// Clave manual de ordenamiento. Solo se usa si la tabla no tiene
    /// `PRIMARY KEY` ni una clave `UNIQUE NOT NULL` utilizable en ambos lados.
    pub key_columns: Option<Vec<String>>,
    /// Columnas comunes que no se comparan ni se sincronizan.
    pub excluded_columns: Vec<String>,
    /// Condiciones `WHERE` aplicadas solo al lado izquierdo.
    pub left_filters: Vec<FilterCondition>,
    /// Condiciones `WHERE` aplicadas solo al lado derecho.
    pub right_filters: Vec<FilterCondition>,
    /// Consultas independientes por lado (sustituyen a la lectura de tablas).
    pub custom_queries: CustomQueries,
}

impl Default for DataDiffOptions {
    fn default() -> Self {
        Self {
            trim_trailing_spaces: false,
            keyless_mode: KeylessMode::Exact,
            blob_mode: BlobMode::Hash,
            blob_threshold: DEFAULT_BLOB_THRESHOLD,
            chunk_size: DEFAULT_CHUNK_SIZE,
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
            key_columns: None,
            excluded_columns: Vec::new(),
            left_filters: Vec::new(),
            right_filters: Vec::new(),
            custom_queries: CustomQueries::default(),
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
    /// Columnas que solo existen a la izquierda.
    pub excluded_left: Vec<String>,
    /// Columnas que solo existen a la derecha.
    pub excluded_right: Vec<String>,
    /// Columnas BLOB excluidas explícitamente por [`BlobMode::Exclude`].
    pub excluded_blobs: Vec<String>,
    /// Columnas comunes excluidas por el usuario.
    pub excluded_columns: Vec<String>,
    /// Filtros ya validados contra el tipo de cada columna.
    pub left_filters: Vec<ResolvedFilter>,
    pub right_filters: Vec<ResolvedFilter>,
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
        let custom = match side {
            DiffSide::Left => self.options.custom_queries.left.as_deref(),
            DiffSide::Right => self.options.custom_queries.right.as_deref(),
        };
        let mut sql = match custom.filter(|query| !query.trim().is_empty()) {
            Some(query) => format!(
                "SELECT {columns} FROM ({}) AS {}",
                query.trim().trim_end_matches(';'),
                quote_ident(engine, "mirror_mirror_query")
            ),
            None => format!(
                "SELECT {columns} FROM {}",
                qualified_table(engine, self.schema(side), self.table(side))
            ),
        };
        let filters = self.filters(side);
        if !filters.is_empty() {
            sql.push_str(" WHERE ");
            let mut parts = Vec::with_capacity(filters.len());
            let mut placeholder = 0usize;
            for filter in filters {
                let column = quote_ident(engine, &filter.column);
                if filter.operator.needs_value() {
                    placeholder += 1;
                    let marker = match engine {
                        DbEngine::Postgres => format!("${placeholder}"),
                        DbEngine::MySql | DbEngine::Sqlite => "?".to_string(),
                    };
                    parts.push(format!("{column} {} {marker}", filter.operator.sql()));
                } else {
                    parts.push(format!("{column} {}", filter.operator.sql()));
                }
            }
            sql.push_str(&parts.join(" AND "));
        }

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

    /// Filtros resueltos del lado indicado.
    pub fn filters(&self, side: DiffSide) -> &[ResolvedFilter] {
        match side {
            DiffSide::Left => &self.left_filters,
            DiffSide::Right => &self.right_filters,
        }
    }

    /// Valores que deben enlazarse con los marcadores de [`Self::select_sql`].
    pub fn filter_values(&self, side: DiffSide) -> Vec<&FilterValue> {
        self.filters(side)
            .iter()
            .filter_map(|filter| filter.value.as_ref())
            .collect()
    }

    pub(super) fn types(&self, side: DiffSide) -> Vec<CanonicalType> {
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
                        DbError::DataDiff(crate::trf!("la clave '{}' no está en la proyección de columnas", _0 = key.name))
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
