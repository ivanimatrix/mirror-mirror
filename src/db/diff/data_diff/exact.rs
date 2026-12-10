//! Comparación exacta de multiconjuntos sin clave única.
//!
//! Cada fila canónica se escribe en una base SQLite temporal privada con su
//! hash BLAKE3 y su codificación binaria. Después se leen ambos lados en orden
//! `(hash, valores)` y se hace un merge: las filas repetidas se contabilizan y
//! las que sobran por cada lado se emiten como `LeftOnly`/`RightOnly`.
//!
//! La memoria está acotada: solo viven la fila actual de cada lado y el búfer
//! de `chunk_size` diferencias. El resto reside en disco y se elimina al
//! terminar.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection, Row, SqliteConnection};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::db::{DbError, DiffSide, DiffStats};

use super::checksum::{hash_values, normalize_values};
use super::codec::{decode_values, encode_values};
use super::stream::{ChunkSender, RowStream};
use super::{
    check_cancel, DataDiffEvent, DataDiffOptions, DataDiffPlan, DataSide, DiffMode, RowDiff,
    StreamRow,
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const INSERT_BATCH: usize = 512;

/// Almacén temporal privado para el ordenamiento externo.
struct ExactStore {
    dir: PathBuf,
    path: PathBuf,
}

impl ExactStore {
    fn create() -> Result<Self, DbError> {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!(
            "mirror-mirror-exact-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).map_err(|error| {
            DbError::DataDiff(format!(
                "no se pudo crear el almacén temporal exacto {}: {error}",
                dir.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|error| {
                let _ = fs::remove_dir_all(&dir);
                DbError::DataDiff(format!(
                    "no se pudieron restringir los permisos de {}: {error}",
                    dir.display()
                ))
            })?;
        }
        Ok(Self {
            path: dir.join("exact.sqlite3"),
            dir,
        })
    }

    async fn open(&self) -> Result<SqliteConnection, DbError> {
        let options = SqliteConnectOptions::new()
            .filename(&self.path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Off)
            .busy_timeout(Duration::from_secs(60));
        SqliteConnection::connect_with(&options)
            .await
            .map_err(|error| {
                DbError::DataDiff(format!(
                    "no se pudo abrir el almacén temporal exacto {}: {error}",
                    self.path.display()
                ))
            })
    }
}

impl Drop for ExactStore {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

async fn init(conn: &mut SqliteConnection) -> Result<(), DbError> {
    sqlx::query(
        "CREATE TABLE left_rows (
            id INTEGER PRIMARY KEY,
            hash BLOB NOT NULL,
            payload BLOB NOT NULL
        )",
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "CREATE TABLE right_rows (
            id INTEGER PRIMARY KEY,
            hash BLOB NOT NULL,
            payload BLOB NOT NULL
        )",
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query("CREATE INDEX left_rows_order ON left_rows(hash, payload)")
        .execute(&mut *conn)
        .await?;
    sqlx::query("CREATE INDEX right_rows_order ON right_rows(hash, payload)")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn run_exact(
    left: &DataSide,
    right: &DataSide,
    plan: &DataDiffPlan,
    options: &DataDiffOptions,
    cancel: &CancellationToken,
    tx: mpsc::Sender<DataDiffEvent>,
) -> Result<DiffStats, DbError> {
    let store = ExactStore::create()?;
    let mut conn = store.open().await?;
    init(&mut conn).await?;

    let left_sql = plan.select_sql(DiffSide::Left, left.engine());
    let right_sql = plan.select_sql(DiffSide::Right, right.engine());
    let left_types = plan.types(DiffSide::Left);
    let right_types = plan.types(DiffSide::Right);

    let mut left_stream = left.stream(&left_sql, &plan.filter_values(DiffSide::Left))?;
    let left_count = fill_side(
        &mut conn,
        "left_rows",
        &mut left_stream,
        &left_types,
        options,
        cancel,
    )
    .await?;
    let mut right_stream = right.stream(&right_sql, &plan.filter_values(DiffSide::Right))?;
    let right_count = fill_side(
        &mut conn,
        "right_rows",
        &mut right_stream,
        &right_types,
        options,
        cancel,
    )
    .await?;
    let _ = conn.close().await;

    let mut left_conn = store.open().await?;
    let mut right_conn = store.open().await?;
    let mut left_rows = sqlx::query("SELECT hash, payload FROM left_rows ORDER BY hash, payload")
        .fetch(&mut left_conn);
    let mut right_rows = sqlx::query("SELECT hash, payload FROM right_rows ORDER BY hash, payload")
        .fetch(&mut right_conn);

    let mut stats = DiffStats {
        mode: DiffMode::Exact,
        total_left: left_count,
        total_right: right_count,
        ..DiffStats::default()
    };
    let mut sender = ChunkSender::new(tx.clone(), options.chunk_size);

    let mut next_left = next_exact(&mut left_rows, cancel).await?;
    let mut next_right = next_exact(&mut right_rows, cancel).await?;
    loop {
        check_cancel(cancel)?;
        let ordering = match (&next_left, &next_right) {
            (None, None) => None,
            (Some(_), None) => Some(std::cmp::Ordering::Less),
            (None, Some(_)) => Some(std::cmp::Ordering::Greater),
            (Some(left), Some(right)) => Some(
                left.hash
                    .as_slice()
                    .cmp(right.hash.as_slice())
                    .then_with(|| left.values.as_slice().cmp(right.values.as_slice())),
            ),
        };
        let Some(ordering) = ordering else {
            break;
        };
        match ordering {
            std::cmp::Ordering::Less => {
                let row = next_left.take().ok_or_else(|| {
                    DbError::DataDiff("fila izquierda ausente en el modo exacto".into())
                })?;
                stats.left_only += 1;
                if !sender
                    .push(RowDiff::LeftOnly(row.into_stream_row()?))
                    .await?
                {
                    return Ok(stats);
                }
                next_left = next_exact(&mut left_rows, cancel).await?;
            }
            std::cmp::Ordering::Greater => {
                let row = next_right.take().ok_or_else(|| {
                    DbError::DataDiff("fila derecha ausente en el modo exacto".into())
                })?;
                stats.right_only += 1;
                if !sender
                    .push(RowDiff::RightOnly(row.into_stream_row()?))
                    .await?
                {
                    return Ok(stats);
                }
                next_right = next_exact(&mut right_rows, cancel).await?;
            }
            std::cmp::Ordering::Equal => {
                stats.identical_rows += 1;
                next_left = next_exact(&mut left_rows, cancel).await?;
                next_right = next_exact(&mut right_rows, cancel).await?;
            }
        }
    }
    sender.flush().await?;
    let _ = tx.send(DataDiffEvent::Finished(stats)).await;
    Ok(stats)
}

async fn fill_side(
    conn: &mut SqliteConnection,
    table: &str,
    stream: &mut RowStream<'_>,
    types: &[crate::db::CanonicalType],
    options: &DataDiffOptions,
    cancel: &CancellationToken,
) -> Result<u64, DbError> {
    let mut count = 0u64;
    let mut batch: Vec<([u8; 32], Vec<u8>)> = Vec::with_capacity(INSERT_BATCH);
    loop {
        check_cancel(cancel)?;
        let Some(values) = stream.next(types, options, cancel).await? else {
            break;
        };
        let values = normalize_values(values, options);
        let hash = hash_values(&values);
        let encoded = encode_values(&values)?;
        batch.push((hash, encoded));
        count += 1;
        if batch.len() >= INSERT_BATCH {
            insert_batch(conn, table, &mut batch).await?;
        }
    }
    insert_batch(conn, table, &mut batch).await?;
    Ok(count)
}

async fn insert_batch(
    conn: &mut SqliteConnection,
    table: &str,
    batch: &mut Vec<([u8; 32], Vec<u8>)>,
) -> Result<(), DbError> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut tx = conn.begin().await?;
    for (hash, values) in batch.iter() {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {table} (hash, payload) VALUES (?, ?)"
        )))
        .bind(hash.to_vec())
        .bind(values)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    batch.clear();
    Ok(())
}

struct ExactRow {
    hash: [u8; 32],
    values: Vec<u8>,
}

impl ExactRow {
    fn into_stream_row(self) -> Result<StreamRow, DbError> {
        let values = decode_values(&self.values)?;
        Ok(StreamRow {
            pk: Vec::new().into_boxed_slice(),
            values,
            row_hash: self.hash,
        })
    }
}

async fn next_exact(
    rows: &mut futures::stream::BoxStream<'_, Result<sqlx::sqlite::SqliteRow, sqlx::Error>>,
    cancel: &CancellationToken,
) -> Result<Option<ExactRow>, DbError> {
    let item = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(DbError::Cancelled),
        item = rows.next() => item,
    };
    let Some(row) = item else {
        return Ok(None);
    };
    let row = row?;
    let hash: Vec<u8> = row.try_get("hash")?;
    let values: Vec<u8> = row.try_get("payload")?;
    let hash = hash
        .try_into()
        .map_err(|_| DbError::DataDiff("hash corrupto en el modo exacto".to_string()))?;
    Ok(Some(ExactRow { hash, values }))
}
