//! Tests del motor de data diff (plan, merge, checksum, blobs y cancelación).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use bigdecimal::BigDecimal;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::db::introspect::sqlite::SqliteIntrospector;
use crate::db::model::{normalize_f64, CanonicalValue, Table};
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
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
    )
    .expect("plan not null");
    assert_eq!(not_null.mode, DiffMode::Merge);
    assert_eq!(not_null.key[0].name, "email");

    let nullable = build_plan(
        "main",
        &table(&left, "u_nullable").await,
        "main",
        &table(&right, "u_nullable").await,
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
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

    let (result, collected) = collect_diff(
        &left,
        &right,
        "logs",
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
    )
    .await;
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
    let (result, collected) = collect_diff(
        &left,
        &right,
        "logs",
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
    )
    .await;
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
    let (result, collected) = collect_diff(
        &left,
        &right,
        "logs",
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
    )
    .await;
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
            ..DataDiffOptions {
                keyless_mode: KeylessMode::Checksum,
                ..DataDiffOptions::default()
            }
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

    let (result, collected) = collect_diff(&left, &right, "t", DataDiffOptions::default()).await;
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
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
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
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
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

    let (result, collected) = collect_diff(&left, &right, "t", DataDiffOptions::default()).await;
    let stats = result.expect("diff con izquierda vacía");
    assert_eq!(stats.identical_rows, 0);
    assert_eq!(stats.left_only, 0);
    assert_eq!(stats.right_only, 3);
    assert_eq!(stats.total_left, 0);
    assert_eq!(stats.total_right, 3);
    assert_eq!(collected.right_only, 3);

    right.exec("DELETE FROM t;").await;
    left.exec("INSERT INTO t VALUES (1, 'a'), (2, 'b');").await;

    let (result, collected) = collect_diff(&left, &right, "t", DataDiffOptions::default()).await;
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

    let (result, collected) = collect_diff(&left, &right, "b", DataDiffOptions::default()).await;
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
    let a = CanonicalValue::Decimal("10.50".parse::<BigDecimal>().expect("decimal").normalized());
    let b = CanonicalValue::Decimal("10.5".parse::<BigDecimal>().expect("decimal").normalized());
    assert_eq!(hash_values(&[a]), hash_values(&[b]));
    assert_eq!(normalize_f64(-0.0), normalize_f64(0.0));
    assert_eq!(normalize_f64(f64::NAN), 0x7ff8_0000_0000_0000);
}

#[test]
fn canal_de_eventos_tiene_capacidad_acotada() {
    let options = DataDiffOptions {
        channel_capacity: 7,
        ..DataDiffOptions::default()
    };
    let (tx, _rx) = data_diff_channel(&options);
    assert_eq!(tx.max_capacity(), 7);
    assert_eq!(tx.capacity(), 7);

    // La capacidad cero se sanea a 1: nunca hay un canal ilimitado.
    let options = DataDiffOptions {
        channel_capacity: 0,
        ..DataDiffOptions::default()
    };
    let (tx, _rx) = data_diff_channel(&options);
    assert_eq!(tx.max_capacity(), 1);
}

#[tokio::test]
async fn modo_blob_tamano_no_presenta_contenido_distinto_como_igual() {
    let left = TempDb::new("blob-size-left").await;
    let right = TempDb::new("blob-size-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE b (id INTEGER PRIMARY KEY, data BLOB);")
            .await;
    }
    left.exec("INSERT INTO b VALUES (1, x'0000000000');").await;
    right.exec("INSERT INTO b VALUES (1, x'0101010101');").await;

    let options = DataDiffOptions {
        blob_mode: BlobMode::Size,
        blob_threshold: 4,
        ..DataDiffOptions::default()
    };
    let (result, collected) = collect_diff(&left, &right, "b", options).await;
    let stats = result.expect("diff con modo tamaño");
    // El modo es explícito: el mismo tamaño se considera igual, pero la celda
    // conserva la variante que indica que el contenido no se comparó.
    assert_eq!(stats.modified, 0);
    assert_eq!(stats.identical_rows, 1);
    assert!(collected.samples.is_empty());

    // En modo completo el mismo par sí difiere y conserva los bytes.
    let options = DataDiffOptions {
        blob_mode: BlobMode::Full,
        blob_threshold: 4,
        ..DataDiffOptions::default()
    };
    let (result, collected) = collect_diff(&left, &right, "b", options).await;
    assert_eq!(result.expect("diff completo").modified, 1);
    match &collected.samples[0] {
        RowDiff::Modified { left, right, .. } => {
            assert!(matches!(left.values[1], CanonicalValue::Bytes(_)));
            assert!(matches!(right.values[1], CanonicalValue::Bytes(_)));
            assert_ne!(left.values[1], right.values[1]);
        }
        other => panic!("se esperaba una fila modificada: {other:?}"),
    }

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn modo_blob_excluir_quita_las_columnas_del_plan() {
    let left = TempDb::new("blob-exclude-left").await;
    let right = TempDb::new("blob-exclude-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE b (id INTEGER PRIMARY KEY, data BLOB, note TEXT);")
            .await;
    }
    left.exec("INSERT INTO b VALUES (1, x'00', 'igual');").await;
    right
        .exec("INSERT INTO b VALUES (1, x'01', 'igual');")
        .await;

    let left_table = table(&left, "b").await;
    let right_table = table(&right, "b").await;
    let plan = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            blob_mode: BlobMode::Exclude,
            ..DataDiffOptions::default()
        },
    )
    .expect("plan sin BLOB");
    assert_eq!(plan.excluded_blobs, vec!["data".to_string()]);
    assert!(!plan.columns.iter().any(|column| column.name == "data"));
    assert!(plan
        .select_sql(DiffSide::Left, DbEngine::Sqlite)
        .contains("note"));

    left.close().await;
    right.close().await;
}

/// Medición manual de escala (RAM externa con `/usr/bin/time -v`).
///
/// Se ejecuta solo bajo demanda:
/// `MIRROR_BENCH_ROWS=100000 cargo test --release --locked --offline \
///   --lib medicion_de_almacen_y_script -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "medición manual de rendimiento"]
async fn medicion_de_almacen_y_script() {
    fn rss_peak_kb() -> u64 {
        // Solo diagnóstico local en Linux; en otros sistemas devuelve 0.
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status.lines().find_map(|line| {
                    line.strip_prefix("VmHWM:")?
                        .trim()
                        .trim_end_matches(" kB")
                        .parse()
                        .ok()
                })
            })
            .unwrap_or(0)
    }

    use std::io::{BufWriter, Write};
    use std::time::Instant;

    use sqlx::Connection;

    use crate::db::diff::{DmlScriptBuilder, FileSink, ScriptSink, SyncOptions};

    let rows: i64 = std::env::var("MIRROR_BENCH_ROWS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(10_000);
    let exact = std::env::var("MIRROR_BENCH_EXACT").is_ok();
    let left = TempDb::new("bench-left").await;
    let right = TempDb::new("bench-right").await;
    let create = if exact {
        "CREATE TABLE bench (id INTEGER, name TEXT, amount INTEGER);"
    } else {
        "CREATE TABLE bench (id INTEGER PRIMARY KEY, name TEXT, amount INTEGER);"
    };
    for db in [&left, &right] {
        db.exec(create).await;
    }
    for chunk_start in (0..rows).step_by(500) {
        let mut values = String::new();
        for id in chunk_start..(chunk_start + 500).min(rows) {
            if !values.is_empty() {
                values.push(',');
            }
            values.push_str(&format!("({id}, 'nombre {id}', {})", id % 97));
        }
        left.exec(&format!("INSERT INTO bench VALUES {values};"))
            .await;
    }
    for chunk_start in (0..rows).step_by(500) {
        let mut values = String::new();
        for id in chunk_start..(chunk_start + 500).min(rows) {
            if !values.is_empty() {
                values.push(',');
            }
            // Todas las filas difieren: el peor caso de un millón de diferencias.
            let name = format!("nombre {id} modificado");
            values.push_str(&format!("({id}, '{name}', {})", id % 97));
        }
        right
            .exec(&format!("INSERT INTO bench VALUES {values};"))
            .await;
    }

    // Libera la caché de página de las bases de prueba antes de medir: en la
    // aplicación real los datos viven en servidores remotos, no en este proceso.
    for db in [&left, &right] {
        for _ in 0..8 {
            db.exec("PRAGMA shrink_memory;").await;
        }
        db.exec("PRAGMA wal_checkpoint(TRUNCATE);").await;
    }

    let left_table = table(&left, "bench").await;
    let right_table = table(&right, "bench").await;
    let plan = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            keyless_mode: KeylessMode::Exact,
            ..DataDiffOptions::default()
        },
    )
    .expect("plan de medición");
    let rss_after_setup = rss_peak_kb();

    let store = DiffStore::create().expect("crear almacén");
    store.init().await.expect("inicializar almacén");
    let mut conn = store.open().await.expect("conectar almacén");

    let started = Instant::now();
    let (mut rx, handle) = spawn_data_diff(
        DataSide::Sqlite(left.pool.clone()),
        DataSide::Sqlite(right.pool.clone()),
        plan.clone(),
        CancellationToken::new(),
    );
    let mut batches = 0usize;
    while let Some(event) = rx.recv().await {
        if let DataDiffEvent::Chunk(chunk) = event {
            store
                .insert_batch(&mut conn, &chunk)
                .await
                .expect("insertar lote");
            batches += 1;
        }
    }
    let stats = handle.await.expect("tarea de medición").expect("diff");
    let diff_and_insert = started.elapsed();
    let rss_after_insert = rss_peak_kb();
    let _ = conn.close().await;

    let started = Instant::now();
    let page = store.page(StoreFilter::All, 0, 256).await.expect("página");
    let page_time = started.elapsed();
    let rss_after_page = rss_peak_kb();
    assert_eq!(
        page.len(),
        256.min(store.count().await.expect("contar") as usize)
    );

    let temp_dir = store.path().parent().expect("carpeta del almacén");
    let store_bytes: u64 = std::fs::read_dir(temp_dir)
        .expect("listar almacén")
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum();

    let (script_time, script_bytes, statements) = if plan.mode == DiffMode::Merge {
        let started = Instant::now();
        let script_path = std::env::temp_dir().join(format!(
            "mirror-mirror-bench-{}-{}.sql",
            std::process::id(),
            rows
        ));
        let file = std::fs::File::create(&script_path).expect("crear script");
        let mut sink = FileSink::new(BufWriter::new(file));
        sink.begin().expect("BEGIN");
        {
            let mut builder =
                DmlScriptBuilder::new(&plan, DbEngine::Sqlite, &SyncOptions::default(), &mut sink);
            builder.write_header().expect("cabecera");
            let mut cursor = 0i64;
            loop {
                let batch = store
                    .batch_after(cursor, 1_000)
                    .await
                    .expect("lote para DML");
                if batch.is_empty() {
                    break;
                }
                for (id, diff) in &batch {
                    builder.push(diff).expect("DML");
                    cursor = *id;
                }
            }
            builder.finish().expect("fin DML");
        }
        let statements = sink.statement_count();
        sink.finish().expect("COMMIT");
        sink.into_inner().flush().expect("vaciar script");
        let elapsed = started.elapsed();
        let bytes = std::fs::metadata(&script_path).expect("medir script").len();
        let _ = std::fs::remove_file(&script_path);
        (elapsed, bytes, statements)
    } else {
        (std::time::Duration::ZERO, 0, 0)
    };
    let rss_after_script = rss_peak_kb();

    println!(
        "medicion modo={:?} filas={rows} diferencias={} lotes={batches} diff+insercion={:?} pagina={:?} \
         almacen_bytes={store_bytes} script={:?} script_bytes={script_bytes} sentencias={statements} \
         rss_tras_setup_kb={rss_after_setup} rss_tras_insertar_kb={rss_after_insert} rss_tras_pagina_kb={rss_after_page} rss_tras_script_kb={rss_after_script} rss_pico_kb={}",
        plan.mode,
        stats.left_only + stats.right_only + stats.modified,
        diff_and_insert,
        page_time,
        script_time,
        rss_peak_kb()
    );

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn modo_exacto_trata_duplicados_sin_clave() {
    let left = TempDb::new("exact-left").await;
    let right = TempDb::new("exact-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE dup (name TEXT, amount INTEGER);")
            .await;
    }
    left.exec("INSERT INTO dup VALUES ('a', 1), ('a', 1), ('b', 2);")
        .await;
    right
        .exec("INSERT INTO dup VALUES ('a', 1), ('b', 2), ('b', 2);")
        .await;

    let left_table = table(&left, "dup").await;
    let right_table = table(&right, "dup").await;
    let plan = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            keyless_mode: KeylessMode::Exact,
            ..DataDiffOptions::default()
        },
    )
    .expect("plan exacto");
    assert_eq!(plan.mode, DiffMode::Exact);
    assert!(plan.key.is_empty());

    let (mut rx, handle) = spawn_data_diff(
        DataSide::Sqlite(left.pool.clone()),
        DataSide::Sqlite(right.pool.clone()),
        plan.clone(),
        CancellationToken::new(),
    );
    let mut stats = None;
    let mut left_only = 0;
    let mut right_only = 0;
    while let Some(event) = rx.recv().await {
        match event {
            DataDiffEvent::Chunk(chunk) => {
                for diff in chunk {
                    match diff {
                        RowDiff::LeftOnly(_) => left_only += 1,
                        RowDiff::RightOnly(_) => right_only += 1,
                        RowDiff::Modified { .. } => panic!("el modo exacto no emite modificadas"),
                    }
                }
            }
            DataDiffEvent::Finished(value) => stats = Some(value),
            _ => {}
        }
    }
    let stats = stats.expect("estadísticas finales");
    let _ = handle.await.expect("tarea exacta").expect("diff exacto");
    assert_eq!(stats.mode, DiffMode::Exact);
    assert_eq!(stats.identical_rows, 2);
    assert_eq!(stats.total_left, 3);
    assert_eq!(stats.total_right, 3);
    assert_eq!((left_only, right_only), (1, 1));

    // La misma tabla con la preferencia checksum usa el modo probabilístico.
    let plan = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            keyless_mode: KeylessMode::Checksum,
            ..DataDiffOptions::default()
        },
    )
    .expect("plan checksum");
    assert_eq!(plan.mode, DiffMode::Checksum);

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn modo_exacto_atraviesa_lotes_sin_perder_duplicados() {
    let left = TempDb::new("exact-batch-left").await;
    let right = TempDb::new("exact-batch-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE dup (v TEXT);").await;
    }
    let seed = "WITH RECURSIVE seq(x) AS (\
            SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 1500\
        ) INSERT INTO dup SELECT 'mismo' FROM seq;";
    left.exec(seed).await;
    right.exec(seed).await;
    left.exec("INSERT INTO dup VALUES ('solo izquierda');")
        .await;

    let (result, collected) = collect_diff(
        &left,
        &right,
        "dup",
        DataDiffOptions {
            keyless_mode: KeylessMode::Exact,
            ..DataDiffOptions::default()
        },
    )
    .await;
    let stats = result.expect("exacto por lotes");
    assert_eq!(stats.identical_rows, 1500);
    assert_eq!(stats.left_only, 1);
    assert_eq!(stats.right_only, 0);
    assert_eq!(stats.total_left, 1501);
    assert_eq!(stats.total_right, 1500);
    assert_eq!(collected.left_only, 1);

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn modo_exacto_sin_filas_no_produce_diferencias() {
    let left = TempDb::new("exact-empty-left").await;
    let right = TempDb::new("exact-empty-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE vacia (x TEXT);").await;
    }
    let (result, collected) = collect_diff(
        &left,
        &right,
        "vacia",
        DataDiffOptions {
            keyless_mode: KeylessMode::Exact,
            ..DataDiffOptions::default()
        },
    )
    .await;
    let stats = result.expect("exacto vacío");
    assert_eq!(stats.mode, DiffMode::Exact);
    assert_eq!(stats.total_left, 0);
    assert_eq!(stats.identical_rows, 0);
    assert!(collected.samples.is_empty());

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn filtros_independientes_por_lado_se_enlazan_como_parametros() {
    let left = TempDb::new("filter-left").await;
    let right = TempDb::new("filter-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, amount INTEGER);")
            .await;
    }
    for id in 1..=10 {
        left.exec(&format!("INSERT INTO t VALUES ({id}, {id});"))
            .await;
        right
            .exec(&format!("INSERT INTO t VALUES ({id}, {id});"))
            .await;
    }

    let left_table = table(&left, "t").await;
    let right_table = table(&right, "t").await;
    let options = DataDiffOptions {
        left_filters: vec![FilterCondition {
            column: "amount".to_string(),
            operator: FilterOperator::Greater,
            value: Some("5".to_string()),
        }],
        right_filters: vec![FilterCondition {
            column: "amount".to_string(),
            operator: FilterOperator::LessEq,
            value: Some("5".to_string()),
        }],
        ..DataDiffOptions::default()
    };
    let plan =
        build_plan("main", &left_table, "main", &right_table, options).expect("plan con filtros");
    let left_sql = plan.select_sql(DiffSide::Left, DbEngine::Sqlite);
    let right_sql = plan.select_sql(DiffSide::Right, DbEngine::Sqlite);
    assert!(left_sql.contains("\"amount\" > ?"));
    assert!(right_sql.contains("\"amount\" <= ?"));
    assert!(left_sql.contains("ORDER BY"));
    // El valor nunca se concatena en el SQL.
    assert!(!left_sql.contains('5'));

    let (mut rx, handle) = spawn_data_diff(
        DataSide::Sqlite(left.pool.clone()),
        DataSide::Sqlite(right.pool.clone()),
        plan,
        CancellationToken::new(),
    );
    let mut stats = None;
    while let Some(event) = rx.recv().await {
        if let DataDiffEvent::Finished(value) = event {
            stats = Some(value);
        }
    }
    let stats = stats.expect("estadísticas");
    let _ = handle.await.expect("tarea").expect("diff filtrado");
    assert_eq!(stats.left_only, 5);
    assert_eq!(stats.right_only, 5);
    assert_eq!(stats.identical_rows, 0);

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn filtro_invalido_o_columna_inexistente_es_error() {
    let left = TempDb::new("filter-error-left").await;
    let right = TempDb::new("filter-error-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY);").await;
    }
    let left_table = table(&left, "t").await;
    let right_table = table(&right, "t").await;

    let error = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            left_filters: vec![FilterCondition {
                column: "no_existe".to_string(),
                operator: FilterOperator::Eq,
                value: Some("1".to_string()),
            }],
            ..DataDiffOptions::default()
        },
    )
    .expect_err("columna inexistente");
    assert!(error.to_string().contains("no existe"));

    let error = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            left_filters: vec![FilterCondition {
                column: "id".to_string(),
                operator: FilterOperator::Eq,
                value: Some("no-numero".to_string()),
            }],
            ..DataDiffOptions::default()
        },
    )
    .expect_err("valor inválido");
    assert!(error.to_string().contains("entero"));

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn columnas_excluidas_no_se_proyectan_ni_forman_parte_de_la_clave() {
    let left = TempDb::new("column-left").await;
    let right = TempDb::new("column-right").await;
    for db in [&left, &right] {
        db.exec(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, secreto TEXT, publico TEXT, UNIQUE(secreto));",
        )
        .await;
        db.exec("INSERT INTO t VALUES (1, 'x', 'a');").await;
    }
    let left_table = table(&left, "t").await;
    let right_table = table(&right, "t").await;
    let plan = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            excluded_columns: vec!["secreto".to_string()],
            ..DataDiffOptions::default()
        },
    )
    .expect("plan sin columna");
    assert!(plan.excluded_columns.contains(&"secreto".to_string()));
    assert!(!plan.columns.iter().any(|column| column.name == "secreto"));
    assert!(plan.key.iter().all(|key| key.name != "secreto"));
    assert!(!plan
        .select_sql(DiffSide::Left, DbEngine::Sqlite)
        .contains("\"secreto\""));

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn consultas_personalizadas_sustituyen_la_lectura_de_tablas() {
    let left = TempDb::new("query-left").await;
    let right = TempDb::new("query-right").await;
    for db in [&left, &right] {
        db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT);")
            .await;
    }
    for id in 1..=5 {
        left.exec(&format!("INSERT INTO t VALUES ({id}, 'n{id}');"))
            .await;
        right
            .exec(&format!("INSERT INTO t VALUES ({id}, 'n{id}');"))
            .await;
    }
    let left_table = table(&left, "t").await;
    let right_table = table(&right, "t").await;
    let plan = build_plan(
        "main",
        &left_table,
        "main",
        &right_table,
        DataDiffOptions {
            custom_queries: CustomQueries {
                left: Some("SELECT id, name FROM t WHERE id <= 4".to_string()),
                right: Some("SELECT id, name FROM t WHERE id >= 2".to_string()),
            },
            ..DataDiffOptions::default()
        },
    )
    .expect("plan con consultas");
    let sql = plan.select_sql(DiffSide::Left, DbEngine::Sqlite);
    assert!(sql.contains("FROM (SELECT id, name FROM t WHERE id <= 4) AS"));
    assert!(!sql.contains("FROM \"main\""));

    let (mut rx, handle) = spawn_data_diff(
        DataSide::Sqlite(left.pool.clone()),
        DataSide::Sqlite(right.pool.clone()),
        plan,
        CancellationToken::new(),
    );
    let mut stats = None;
    while let Some(event) = rx.recv().await {
        if let DataDiffEvent::Finished(value) = event {
            stats = Some(value);
        }
    }
    let stats = stats.expect("estadísticas de consultas");
    let _ = handle.await.expect("tarea").expect("diff de consultas");
    assert_eq!(stats.identical_rows, 3);
    assert_eq!(stats.left_only, 1);
    assert_eq!(stats.right_only, 1);

    left.close().await;
    right.close().await;
}
