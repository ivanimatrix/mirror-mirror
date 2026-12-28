//! Canales, merge-join ordenado y emisión incremental de eventos.
//!
//! La memoria está acotada: se conservan la fila actual de cada lado, la clave
//! anterior por lado y un búfer de `chunk_size` diferencias. El canal de Tokio
//! tiene capacidad fija, de modo que `send(...).await` aplica backpressure.

use std::cmp::Ordering;

use futures::stream::BoxStream;
use futures::StreamExt;
use sqlx::mysql::MySqlRow;
use sqlx::postgres::PgRow;
use sqlx::sqlite::SqliteRow;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::db::connection::DbPool;
use crate::db::model::{CanonicalType, CanonicalValue};
use crate::db::{DbEngine, DbError};

use super::checksum::{hash_values, normalize_values, run_checksum};
use super::decode::{decode_mysql_row, decode_postgres_row, decode_sqlite_row};
use super::{
    check_cancel, DataDiffEvent, DataDiffOptions, DataDiffPlan, DataSide, DiffMode, DiffSide,
    DiffStats, RowDiff, StreamRow,
};

impl DataSide {
    /// Extrae el pool concreto de un [`DbPool`].
    pub fn from_pool(pool: &DbPool) -> Result<Self, DbError> {
        match pool.engine() {
            DbEngine::Postgres => pool
                .postgres()
                .cloned()
                .map(DataSide::Postgres)
                .ok_or_else(|| DbError::DataDiff(crate::i18n::tr("el pool no es de PostgreSQL").into())),
            DbEngine::MySql => pool
                .mysql()
                .cloned()
                .map(DataSide::MySql)
                .ok_or_else(|| DbError::DataDiff(crate::i18n::tr("el pool no es de MySQL").into())),
            DbEngine::Sqlite => pool
                .sqlite()
                .cloned()
                .map(DataSide::Sqlite)
                .ok_or_else(|| DbError::DataDiff(crate::i18n::tr("el pool no es de SQLite").into())),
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

    pub(super) fn stream(
        &self,
        sql: &str,
        values: &[&super::FilterValue],
    ) -> Result<RowStream<'_>, DbError> {
        Ok(match self {
            DataSide::Postgres(pool) => {
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
                for value in values {
                    query = bind_postgres(query, value);
                }
                RowStream::Postgres(query.fetch(pool))
            }
            DataSide::MySql(pool) => {
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
                for value in values {
                    query = bind_mysql(query, value);
                }
                RowStream::MySql(query.fetch(pool))
            }
            DataSide::Sqlite(pool) => {
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
                for value in values {
                    query = bind_sqlite(query, value);
                }
                RowStream::Sqlite(query.fetch(pool))
            }
        })
    }
}

fn bind_postgres<'q>(
    query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    value: &super::FilterValue,
) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
    match value {
        super::FilterValue::Null => query.bind(Option::<String>::None),
        super::FilterValue::Bool(value) => query.bind(*value),
        super::FilterValue::Int(value) => query.bind(*value),
        super::FilterValue::Decimal(value) => query.bind(value.clone()),
        super::FilterValue::Float(value) => query.bind(*value),
        super::FilterValue::Text(value) => query.bind(value.clone()),
        super::FilterValue::Date(value) => query.bind(*value),
        super::FilterValue::Time(value) => query.bind(*value),
        super::FilterValue::DateTime(value) => query.bind(*value),
        super::FilterValue::Uuid(value) => query.bind(*value),
        super::FilterValue::Json(value) => query.bind(value.clone()),
    }
}

fn bind_mysql<'q>(
    query: sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>,
    value: &super::FilterValue,
) -> sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments> {
    match value {
        super::FilterValue::Null => query.bind(Option::<String>::None),
        super::FilterValue::Bool(value) => query.bind(*value),
        super::FilterValue::Int(value) => query.bind(*value),
        super::FilterValue::Decimal(value) => query.bind(value.clone()),
        super::FilterValue::Float(value) => query.bind(*value),
        super::FilterValue::Text(value) => query.bind(value.clone()),
        super::FilterValue::Date(value) => query.bind(*value),
        super::FilterValue::Time(value) => query.bind(*value),
        super::FilterValue::DateTime(value) => query.bind(*value),
        super::FilterValue::Uuid(value) => query.bind(value.to_string()),
        super::FilterValue::Json(value) => query.bind(value.clone()),
    }
}

fn bind_sqlite<'q>(
    query: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    value: &super::FilterValue,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    match value {
        super::FilterValue::Null => query.bind(Option::<String>::None),
        super::FilterValue::Bool(value) => query.bind(*value),
        super::FilterValue::Int(value) => query.bind(*value),
        super::FilterValue::Decimal(value) => query.bind(value.to_string()),
        super::FilterValue::Float(value) => query.bind(*value),
        super::FilterValue::Text(value) => query.bind(value.clone()),
        super::FilterValue::Date(value) => query.bind(value.format("%Y-%m-%d").to_string()),
        super::FilterValue::Time(value) => query.bind(value.format("%H:%M:%S%.6f").to_string()),
        super::FilterValue::DateTime(value) => {
            query.bind(value.format("%Y-%m-%d %H:%M:%S%.6f").to_string())
        }
        super::FilterValue::Uuid(value) => query.bind(value.to_string()),
        super::FilterValue::Json(value) => query.bind(value.clone()),
    }
}

pub(super) enum RowStream<'a> {
    Postgres(BoxStream<'a, Result<PgRow, sqlx::Error>>),
    MySql(BoxStream<'a, Result<MySqlRow, sqlx::Error>>),
    Sqlite(BoxStream<'a, Result<SqliteRow, sqlx::Error>>),
}

impl RowStream<'_> {
    pub(super) async fn next(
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

/// Crea el canal de eventos con la capacidad configurada.
///
/// Auditoría 2.4: la capacidad es siempre finita (`DEFAULT_CHANNEL_CAPACITY`
/// o el valor del plan, nunca menos de 1). El canal no crece sin límite y el
/// `send(...).await` del productor se suspende cuando está lleno.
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
    // Auditoría 2.4: capacidad acotada; la tarea productora queda bloqueada en
    // `send().await` si el consumidor no drena el canal (backpressure).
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
            crate::i18n::tr("no hay columnas para comparar datos").into(),
        ));
    }
    if plan.columns.len() > usize::from(u16::MAX) {
        return Err(DbError::DataDiff(
            crate::i18n::tr("la tabla tiene demasiadas columnas para el diff").into(),
        ));
    }
    if plan.mode == DiffMode::Merge && plan.key.is_empty() {
        return Err(DbError::DataDiff(
            crate::i18n::tr("el modo merge requiere una clave de ordenamiento").into(),
        ));
    }
    let options = plan.options.clone().sanitized();
    match plan.mode {
        DiffMode::Merge => run_merge(&left, &right, &plan, &options, cancel, tx).await,
        DiffMode::Checksum => run_checksum(&left, &right, &plan, &options, cancel, tx).await,
        DiffMode::Exact => {
            super::exact::run_exact(&left, &right, &plan, &options, cancel, tx).await
        }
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

    let mut left_stream = left.stream(&left_sql, &plan.filter_values(DiffSide::Left))?;
    let mut right_stream = right.stream(&right_sql, &plan.filter_values(DiffSide::Right))?;
    // Auditoría 2.4: solo se retienen la fila actual de cada lado
    // (`current_*`) y la clave anterior por lado (`previous_*`, una fila cada
    // una). En ningún momento se acumula el conjunto completo de filas.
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
                    DbError::DataDiff(crate::i18n::tr("fila izquierda ausente en el merge").into())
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
                    .ok_or_else(|| DbError::DataDiff(crate::i18n::tr("fila derecha ausente en el merge").into()))?;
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
                    DbError::DataDiff(crate::i18n::tr("fila izquierda ausente en el merge").into())
                })?;
                let right_row = current_right
                    .take()
                    .ok_or_else(|| DbError::DataDiff(crate::i18n::tr("fila derecha ausente en el merge").into()))?;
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
            DbError::DataDiff(crate::trf!("la clave de '{table}' apunta a una columna fuera de la proyección", table = table))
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
    // Auditoría 2.4: `previous` conserva únicamente la clave de la fila
    // anterior para verificar la monotonicidad (una clave, no un histórico de
    // filas). `values` es la fila actual y se mueve al `StreamRow` que se
    // emite o se descarta en el merge.

    let values = normalize_values(values, options);
    let row_hash = hash_values(&values);

    Ok(Some(StreamRow {
        pk,
        values: values.into_boxed_slice(),
        row_hash,
    }))
}

/// Acumula diferencias en lotes de tamaño fijo antes de enviarlas.
///
/// Auditoría 2.4: el búfer nunca supera `chunk_size` elementos; al llenarse se
/// envía por el canal acotado. La cota global es aproximadamente
/// `channel_capacity * chunk_size` diferencias en vuelo, no el total de filas.
pub(super) struct ChunkSender {
    tx: mpsc::Sender<DataDiffEvent>,
    buffer: Vec<RowDiff>,
    chunk_size: usize,
}

impl ChunkSender {
    pub(super) fn new(tx: mpsc::Sender<DataDiffEvent>, chunk_size: usize) -> Self {
        let chunk_size = chunk_size.max(1);
        Self {
            tx,
            buffer: Vec::with_capacity(chunk_size),
            chunk_size,
        }
    }

    pub(super) async fn push(&mut self, diff: RowDiff) -> Result<bool, DbError> {
        self.buffer.push(diff);
        if self.buffer.len() >= self.chunk_size {
            self.flush().await
        } else {
            Ok(true)
        }
    }

    pub(super) async fn flush(&mut self) -> Result<bool, DbError> {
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
