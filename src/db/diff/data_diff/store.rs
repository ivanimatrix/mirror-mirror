//! Almacenamiento temporal en SQLite de las diferencias de filas.
//!
//! El motor de *data diff* mantiene la memoria acotada, pero la interfaz no
//! puede conservar un millón de `RowDiff` en un `Vec`. Cada diferencia se
//! inserta por lotes en una base SQLite temporal privada y la grilla consulta
//! solo la página visible. El archivo se elimina al cerrar o cancelar la
//! comparación; nunca guarda credenciales.
//!
//! Los valores se codifican en un formato binario compacto propio (no JSON)
//! para no inflar el archivo con números de bytes ni texto escapado.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection, Row, SqliteConnection};

use crate::db::model::CanonicalValue;
use crate::db::DbError;

use super::codec::{decode_u16s, decode_values, encode_u16s, encode_values};
use super::{RowDiff, StreamRow};

/// Contador para que dos almacenes del mismo proceso no colisionen.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

const PAGE_LIMIT_MAX: usize = 2_000;

/// Filtro aplicable a las filas guardadas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreFilter {
    #[default]
    All,
    LeftOnly,
    RightOnly,
    Modified,
}

impl StoreFilter {
    fn kind(self) -> Option<i64> {
        match self {
            StoreFilter::All => None,
            StoreFilter::LeftOnly => Some(KIND_LEFT_ONLY),
            StoreFilter::RightOnly => Some(KIND_RIGHT_ONLY),
            StoreFilter::Modified => Some(KIND_MODIFIED),
        }
    }
}

const KIND_LEFT_ONLY: i64 = 0;
const KIND_RIGHT_ONLY: i64 = 1;
const KIND_MODIFIED: i64 = 2;

/// Almacén temporal de diferencias.
///
/// Es barato de clonar mediante `Arc`. Las conexiones se abren bajo demanda:
/// el escritor las mantiene durante la comparación y la grilla abre una para
/// cada página visible, de modo que no queden descriptores abiertos al limpiar.
pub struct DiffStore {
    dir: PathBuf,
    path: PathBuf,
}

impl DiffStore {
    /// Crea la carpeta privada y el esquema de la base temporal.
    ///
    /// La creación del directorio es síncrona para poder asociar el almacén a
    /// la grilla antes de lanzar la comparación. El esquema se crea después con
    /// [`DiffStore::init`] desde la tarea de fondo.
    pub fn create() -> Result<Self, DbError> {
        Self::create_in(&std::env::temp_dir())
    }

    fn create_in(parent: &Path) -> Result<Self, DbError> {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let dir = parent.join(format!(
            "mirror-mirror-datadiff-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).map_err(|error| {
            DbError::DataDiff(format!(
                "no se pudo crear el almacén temporal {}: {error}",
                dir.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Datos potencialmente sensibles: solo el usuario puede leerlos.
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(|error| {
                let _ = fs::remove_dir_all(&dir);
                DbError::DataDiff(format!(
                    "no se pudieron restringir los permisos de {}: {error}",
                    dir.display()
                ))
            })?;
        }
        Ok(Self {
            path: dir.join("diff.sqlite3"),
            dir,
        })
    }

    /// Prepara el archivo y la tabla. Debe llamarse una vez antes de escribir.
    pub async fn init(&self) -> Result<(), DbError> {
        let mut conn = self.open().await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS diff_rows (
                id INTEGER PRIMARY KEY,
                kind INTEGER NOT NULL,
                pk BLOB NOT NULL,
                left_values BLOB,
                right_values BLOB,
                diff_cols BLOB
            )",
        )
        .execute(&mut conn)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS diff_rows_kind ON diff_rows(kind, id)")
            .execute(&mut conn)
            .await?;
        let _ = conn.close().await;
        Ok(())
    }

    /// Abre una conexión nueva (escritor o lector).
    pub async fn open(&self) -> Result<SqliteConnection, DbError> {
        let options = SqliteConnectOptions::new()
            .filename(&self.path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            // El archivo es temporal: no se necesita durabilidad ante cortes.
            .synchronous(SqliteSynchronous::Off)
            .busy_timeout(Duration::from_secs(30));
        SqliteConnection::connect_with(&options)
            .await
            .map_err(|error| {
                DbError::DataDiff(format!(
                    "no se pudo abrir el almacén temporal {}: {error}",
                    self.path.display()
                ))
            })
    }

    /// Inserta un lote dentro de una transacción (una sincronización por lote).
    pub async fn insert_batch(
        &self,
        conn: &mut SqliteConnection,
        rows: &[RowDiff],
    ) -> Result<(), DbError> {
        if rows.is_empty() {
            return Ok(());
        }
        // SQLx mantiene una caché de sentencias por conexión, de modo que el
        // INSERT se prepara una vez aunque se llame por cada fila.
        let mut tx = conn.begin().await?;
        for diff in rows {
            let kind = kind_of(diff);
            let (pk, left, right, diff_cols) = encode_row(diff)?;
            sqlx::query(
                "INSERT INTO diff_rows (kind, pk, left_values, right_values, diff_cols)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(kind)
            .bind(pk)
            .bind(left)
            .bind(right)
            .bind(diff_cols)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Página de filas en el orden de la comparación.
    pub async fn page(
        &self,
        filter: StoreFilter,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<RowDiff>, DbError> {
        let limit = limit.clamp(1, PAGE_LIMIT_MAX) as i64;
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let mut conn = self.open().await?;
        let rows = match filter.kind() {
            Some(kind) => {
                sqlx::query(
                    "SELECT kind, pk, left_values, right_values, diff_cols
                     FROM diff_rows WHERE kind = ? ORDER BY id LIMIT ? OFFSET ?",
                )
                .bind(kind)
                .bind(limit)
                .bind(offset)
                .fetch_all(&mut conn)
                .await?
            }
            None => {
                sqlx::query(
                    "SELECT kind, pk, left_values, right_values, diff_cols
                     FROM diff_rows ORDER BY id LIMIT ? OFFSET ?",
                )
                .bind(limit)
                .bind(offset)
                .fetch_all(&mut conn)
                .await?
            }
        };
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(decode_row(&row)?);
        }
        let _ = conn.close().await;
        Ok(out)
    }

    /// Lote posterior a `after_id`, para generar SQL sin cargar todo.
    pub async fn batch_after(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<(i64, RowDiff)>, DbError> {
        let limit = limit.clamp(1, PAGE_LIMIT_MAX) as i64;
        let mut conn = self.open().await?;
        let rows = sqlx::query(
            "SELECT id, kind, pk, left_values, right_values, diff_cols
             FROM diff_rows WHERE id > ? ORDER BY id LIMIT ?",
        )
        .bind(after_id)
        .bind(limit)
        .fetch_all(&mut conn)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push((row.try_get("id")?, decode_row(&row)?));
        }
        let _ = conn.close().await;
        Ok(out)
    }

    /// Número de diferencias guardadas.
    pub async fn count(&self) -> Result<u64, DbError> {
        let mut conn = self.open().await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM diff_rows")
            .fetch_one(&mut conn)
            .await?;
        let _ = conn.close().await;
        Ok(count.max(0) as u64)
    }

    /// Ruta del archivo temporal (pruebas y diagnóstico).
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for DiffStore {
    fn drop(&mut self) {
        // Las conexiones ya se cerraron; si no, el sistema libera el archivo al
        // cerrarse el proceso. En Unix el borrado funciona incluso con ellas.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn kind_of(diff: &RowDiff) -> i64 {
    match diff {
        RowDiff::LeftOnly(_) => KIND_LEFT_ONLY,
        RowDiff::RightOnly(_) => KIND_RIGHT_ONLY,
        RowDiff::Modified { .. } => KIND_MODIFIED,
    }
}

type EncodedRow = (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);

fn encode_row(diff: &RowDiff) -> Result<EncodedRow, DbError> {
    match diff {
        RowDiff::LeftOnly(row) => Ok((
            encode_values(&row.pk)?,
            Some(encode_values(&row.values)?),
            None,
            None,
        )),
        RowDiff::RightOnly(row) => Ok((
            encode_values(&row.pk)?,
            None,
            Some(encode_values(&row.values)?),
            None,
        )),
        RowDiff::Modified {
            pk,
            left,
            right,
            diff_cols,
        } => Ok((
            encode_values(pk)?,
            Some(encode_values(&left.values)?),
            Some(encode_values(&right.values)?),
            Some(encode_u16s(diff_cols)),
        )),
    }
}

fn decode_row(row: &sqlx::sqlite::SqliteRow) -> Result<RowDiff, DbError> {
    let kind: i64 = row.try_get("kind")?;
    let pk: Vec<u8> = row.try_get("pk")?;
    let left: Option<Vec<u8>> = row.try_get("left_values")?;
    let right: Option<Vec<u8>> = row.try_get("right_values")?;
    let diff_cols: Option<Vec<u8>> = row.try_get("diff_cols")?;
    let pk = decode_values(&pk)?;
    match kind {
        KIND_LEFT_ONLY => {
            let values = decode_required(left, "left_values")?;
            Ok(RowDiff::LeftOnly(StreamRow {
                pk,
                values,
                row_hash: [0; 32],
            }))
        }
        KIND_RIGHT_ONLY => {
            let values = decode_required(right, "right_values")?;
            Ok(RowDiff::RightOnly(StreamRow {
                pk,
                values,
                row_hash: [0; 32],
            }))
        }
        KIND_MODIFIED => {
            let left = decode_required(left, "left_values")?;
            let right = decode_required(right, "right_values")?;
            let diff_cols = decode_u16s(diff_cols.as_deref().unwrap_or_default())?;
            Ok(RowDiff::Modified {
                pk,
                left: StreamRow {
                    pk: vec![].into_boxed_slice(),
                    values: left,
                    row_hash: [0; 32],
                },
                right: StreamRow {
                    pk: vec![].into_boxed_slice(),
                    values: right,
                    row_hash: [0; 32],
                },
                diff_cols,
            })
        }
        other => Err(DbError::DataDiff(format!(
            "almacén temporal corrupto: tipo de fila {other}"
        ))),
    }
}

fn decode_required(value: Option<Vec<u8>>, column: &str) -> Result<Box<[CanonicalValue]>, DbError> {
    match value {
        Some(bytes) => decode_values(&bytes),
        None => Err(DbError::DataDiff(format!(
            "almacén temporal corrupto: falta {column}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::diff::{RowDiff, StreamRow};
    use crate::db::model::CanonicalValue;

    fn row(id: i128, text: &str) -> StreamRow {
        StreamRow {
            pk: vec![CanonicalValue::Int(id)].into_boxed_slice(),
            values: vec![
                CanonicalValue::Int(id),
                CanonicalValue::Text(text.into()),
                CanonicalValue::Null,
            ]
            .into_boxed_slice(),
            row_hash: [7; 32],
        }
    }

    #[tokio::test]
    async fn guarda_y_pagina_las_tres_clases_de_diferencia() {
        let store = DiffStore::create().expect("crear almacén");
        store.init().await.expect("inicializar");
        let mut conn = store.open().await.expect("conectar");
        let original = vec![
            RowDiff::LeftOnly(row(1, "izquierda")),
            RowDiff::RightOnly(row(2, "derecha")),
            RowDiff::Modified {
                pk: vec![CanonicalValue::Int(3)].into_boxed_slice(),
                left: row(3, "nuevo"),
                right: row(3, "viejo"),
                diff_cols: vec![1],
            },
        ];
        store
            .insert_batch(&mut conn, &original)
            .await
            .expect("insertar");
        let _ = conn.close().await;

        let all = store.page(StoreFilter::All, 0, 100).await.expect("página");
        assert_eq!(all.len(), 3);
        assert!(matches!(all[0], RowDiff::LeftOnly(_)));
        assert!(matches!(all[1], RowDiff::RightOnly(_)));
        match &all[2] {
            RowDiff::Modified { diff_cols, .. } => assert_eq!(diff_cols, &[1]),
            other => panic!("se esperaba modificada: {other:?}"),
        }

        let left = store
            .page(StoreFilter::LeftOnly, 0, 100)
            .await
            .expect("página izquierda");
        assert_eq!(left.len(), 1);
        assert_eq!(store.count().await.expect("contar"), 3);

        let batch = store.batch_after(1, 100).await.expect("lote");
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].0, 2);
    }

    #[tokio::test]
    async fn conserva_valores_grandes_y_especiales() {
        let store = DiffStore::create().expect("crear almacén");
        store.init().await.expect("inicializar");
        let mut conn = store.open().await.expect("conectar");
        let mut stream = row(9, "texto con ; y ñ");
        stream.values[1] = CanonicalValue::Bytes(vec![0, 1, 2, 255].into_boxed_slice());
        stream.values[2] = CanonicalValue::LargeBlob {
            byte_len: 70_000,
            hash: [3; 32],
        };
        let diff = RowDiff::LeftOnly(stream);
        store
            .insert_batch(&mut conn, std::slice::from_ref(&diff))
            .await
            .expect("insertar");
        let _ = conn.close().await;

        let page = store.page(StoreFilter::All, 0, 10).await.expect("página");
        match &page[0] {
            RowDiff::LeftOnly(row) => {
                assert_eq!(
                    row.values[1],
                    CanonicalValue::Bytes(vec![0, 1, 2, 255].into_boxed_slice())
                );
                assert_eq!(
                    row.values[2],
                    CanonicalValue::LargeBlob {
                        byte_len: 70_000,
                        hash: [3; 32]
                    }
                );
            }
            other => panic!("fila inesperada: {other:?}"),
        }
    }

    #[tokio::test]
    async fn conserva_el_modo_solo_tamano() {
        let store = DiffStore::create().expect("crear almacén");
        store.init().await.expect("inicializar");
        let mut conn = store.open().await.expect("conectar");
        let mut stream = row(4, "solo tamaño");
        stream.values[2] = CanonicalValue::LargeBlobSize { byte_len: 80_000 };
        store
            .insert_batch(&mut conn, std::slice::from_ref(&RowDiff::LeftOnly(stream)))
            .await
            .expect("insertar");
        let _ = conn.close().await;

        let page = store.page(StoreFilter::All, 0, 10).await.expect("página");
        match &page[0] {
            RowDiff::LeftOnly(row) => assert_eq!(
                row.values[2],
                CanonicalValue::LargeBlobSize { byte_len: 80_000 }
            ),
            other => panic!("fila inesperada: {other:?}"),
        }
    }
}
