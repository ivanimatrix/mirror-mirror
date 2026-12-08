//! Pruebas de integración del comparador de bases de datos.
//!
//! Usan bases SQLite temporales reales para comprobar el diff de esquema
//! (columnas, tipos e índices), el diff de datos en streaming con 50.000 filas
//! y que el script SQL generado se aplica limpiamente sobre la base destino.

use std::path::PathBuf;

use mirror_mirror::db::{
    build_plan, diff_schemas, generate_sync_script, spawn_data_diff, DataDiffEvent,
    DataDiffOptions, DataSide, DiffMode, DiffStats, RowDiff, SchemaIntrospector, SchemaMeta,
    SqliteIntrospector, SyncOptions, Table,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;

/// Base SQLite temporal con un pool reutilizable por las pruebas.
struct TestDb {
    pool: SqlitePool,
    dir: tempfile::TempDir,
}

impl TestDb {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("directorio temporal");
        let path: PathBuf = dir.path().join("db.sqlite");
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .expect("abrir SQLite temporal");
        Self { pool, dir }
    }

    async fn exec(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(&self.pool)
            .await
            .unwrap_or_else(|error| panic!("ejecutar SQL de prueba: {error}\n{sql}"));
    }

    async fn schema(&self) -> SchemaMeta {
        SqliteIntrospector::from_pool(self.pool.clone())
            .introspect_schema("main", &CancellationToken::new())
            .await
            .expect("introspección de esquema")
    }

    async fn table(&self, name: &str) -> Table {
        self.schema()
            .await
            .tables
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("tabla '{name}' no encontrada"))
    }

    async fn close(self) {
        self.pool.close().await;
        drop(self.dir);
    }
}

#[derive(Default)]
struct Collected {
    chunks: usize,
    max_chunk: usize,
    left_only: u64,
    right_only: u64,
    modified: u64,
    samples: Vec<RowDiff>,
    finished: Option<DiffStats>,
}

/// Consume el canal de eventos del data diff sin acumular todas las filas.
async fn collect_diff(
    left: &TestDb,
    right: &TestDb,
    table: &str,
    options: DataDiffOptions,
) -> (DiffStats, Collected) {
    let left_table = left.table(table).await;
    let right_table = right.table(table).await;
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
            DataDiffEvent::Checksum(_) => {}
            DataDiffEvent::Finished(stats) => collected.finished = Some(stats),
        }
    }

    let stats = handle
        .await
        .expect("tarea de data diff")
        .expect("resultado de data diff");
    (stats, collected)
}

#[tokio::test]
async fn schema_diff_detecta_columnas_tipos_e_indices() {
    let left = TestDb::new().await;
    let right = TestDb::new().await;

    left.exec(
        "CREATE TABLE usuarios (\
             id INTEGER PRIMARY KEY, \
             email TEXT NOT NULL, \
             edad INTEGER, \
             creado TEXT\
         );\
         CREATE UNIQUE INDEX ux_usuarios_email ON usuarios(email);",
    )
    .await;
    right
        .exec(
            "CREATE TABLE usuarios (\
             id INTEGER PRIMARY KEY, \
             email TEXT, \
             edad TEXT, \
             activo INTEGER\
         );\
         CREATE INDEX ux_usuarios_email ON usuarios(email);\
         CREATE TABLE solo_derecha (id INTEGER PRIMARY KEY);",
        )
        .await;

    let left_schema = left.schema().await;
    let right_schema = right.schema().await;
    let result = diff_schemas(&left_schema, &right_schema);

    assert_eq!(result.modified_tables(), vec!["usuarios"]);
    assert_eq!(result.only_right_tables(), vec!["solo_derecha"]);
    assert!(result.only_left_tables().is_empty());

    // El DDL canónico refleja el cambio de tipo y de nulabilidad.
    assert!(result.left_ddl.contains("\"edad\" INT64"));
    assert!(result.right_ddl.contains("\"edad\" TEXT"));
    assert!(result.left_ddl.contains("\"email\" TEXT NOT NULL"));
    assert!(result.right_ddl.contains("\"activo\" INT64"));

    // El índice cambia de UNIQUE a normal.
    assert!(result
        .left_ddl
        .contains("UNIQUE INDEX \"ux_usuarios_email\""));
    assert!(result.right_ddl.contains("INDEX \"ux_usuarios_email\""));
    assert!(!result
        .right_ddl
        .contains("UNIQUE INDEX \"ux_usuarios_email\""));

    // El diff textual está listo para el visor de diferencias.
    let unified = result.unified_diff();
    assert!(unified.contains("edad"));
    assert!(unified.contains("solo_derecha"));

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn esquemas_identicos_no_producen_cambios() {
    let left = TestDb::new().await;
    let right = TestDb::new().await;

    let ddl = "CREATE TABLE items (\
                   id INTEGER PRIMARY KEY, \
                   nombre TEXT NOT NULL, \
                   cantidad INTEGER NOT NULL DEFAULT 0\
               );\
               CREATE UNIQUE INDEX ux_items_nombre ON items(nombre);";
    left.exec(ddl).await;
    right.exec(ddl).await;

    let result = diff_schemas(&left.schema().await, &right.schema().await);
    assert!(
        result.is_equal(),
        "cambios inesperados: {:?}",
        result.changes
    );

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn data_diff_de_50k_filas_es_exacto_y_por_chunks() {
    let left = TestDb::new().await;
    let right = TestDb::new().await;

    let create = "CREATE TABLE items (\
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, amount REAL);";
    let seed = "WITH RECURSIVE seq(x) AS (\
            SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 50000\
        ) \
        INSERT INTO items (id, name, amount) \
        SELECT x, 'item-' || x, x * 1.5 FROM seq;";
    left.exec(create).await;
    right.exec(create).await;
    left.exec(seed).await;
    right.exec(seed).await;

    // 10 filas solo a la izquierda, 10 modificadas y 10 solo a la derecha.
    right.exec("DELETE FROM items WHERE id % 5000 = 0;").await;
    right
        .exec("UPDATE items SET amount = amount + 1 WHERE id % 5000 = 1;")
        .await;
    right
        .exec(
            "WITH RECURSIVE seq(x) AS (\
                SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 10\
             ) \
             INSERT INTO items (id, name, amount) \
             SELECT 50000 + x, 'nuevo-' || x, x * 1.0 FROM seq;",
        )
        .await;

    let (stats, collected) = collect_diff(
        &left,
        &right,
        "items",
        DataDiffOptions {
            chunk_size: 256,
            channel_capacity: 16,
            ..DataDiffOptions::default()
        },
    )
    .await;

    assert_eq!(stats.mode, DiffMode::Merge);
    assert_eq!(stats.identical_rows, 49_980);
    assert_eq!(stats.left_only, 10);
    assert_eq!(stats.right_only, 10);
    assert_eq!(stats.modified, 10);
    assert_eq!(stats.total_left, 50_000);
    assert_eq!(stats.total_right, 50_000);

    // Los eventos del canal coinciden con las estadísticas finales.
    assert_eq!(collected.left_only, stats.left_only);
    assert_eq!(collected.right_only, stats.right_only);
    assert_eq!(collected.modified, stats.modified);
    assert_eq!(collected.finished, Some(stats));

    // El streaming nunca entrega más filas de las configuradas por lote.
    assert!(collected.chunks > 0);
    assert!(collected.max_chunk <= 256);
    assert_eq!(collected.samples.len(), 4);

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn script_de_sincronizacion_se_aplica_y_deja_las_bases_iguales() {
    let left = TestDb::new().await;
    let right = TestDb::new().await;

    let schema_sql = "CREATE TABLE items (\
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, amount REAL);";
    left.exec(schema_sql).await;
    right.exec(schema_sql).await;

    // Tabla que solo existe en el origen: el script debe crearla en destino.
    left.exec("CREATE TABLE auditoria (id INTEGER PRIMARY KEY, evento TEXT NOT NULL);")
        .await;

    let seed = "WITH RECURSIVE seq(x) AS (\
            SELECT 1 UNION ALL SELECT x + 1 FROM seq WHERE x < 1000\
        ) \
        INSERT INTO items (id, name, amount) \
        SELECT x, 'item-' || x, x * 1.5 FROM seq;";
    left.exec(seed).await;
    right.exec(seed).await;

    right.exec("DELETE FROM items WHERE id % 100 = 0;").await;
    right
        .exec("UPDATE items SET amount = amount + 10 WHERE id % 100 = 1;")
        .await;
    right
        .exec("INSERT INTO items VALUES (1001, 'extra-1', 0.0), (1002, 'extra-2', 0.0);")
        .await;

    let left_schema = left.schema().await;
    let right_schema = right.schema().await;
    let plan = build_plan(
        "main",
        &left.table("items").await,
        "main",
        &right.table("items").await,
        DataDiffOptions::default(),
    )
    .expect("plan de sincronización");

    let mut diffs = Vec::new();
    let (mut rx, handle) = spawn_data_diff(
        DataSide::Sqlite(left.pool.clone()),
        DataSide::Sqlite(right.pool.clone()),
        plan.clone(),
        CancellationToken::new(),
    );
    while let Some(event) = rx.recv().await {
        match event {
            DataDiffEvent::Chunk(chunk) => diffs.extend(chunk),
            DataDiffEvent::Checksum(_) | DataDiffEvent::Finished(_) => {}
        }
    }
    handle
        .await
        .expect("tarea de data diff")
        .expect("data diff para el script");

    let script = generate_sync_script(
        &left_schema,
        &right_schema,
        &plan,
        &diffs,
        &SyncOptions::default(),
    )
    .expect("generar script de sincronización");

    assert!(script.statements > 0);
    assert!(script.sql.contains("BEGIN;"));
    assert!(script.sql.contains("COMMIT;"));
    assert!(script.sql.contains("CREATE TABLE"));
    assert!(script.sql.contains("auditoria"));
    assert!(script.sql.contains("INSERT INTO"));
    assert!(script.sql.contains("UPDATE"));
    assert!(script.sql.contains("DELETE"));

    // Aplicar el script sobre la base destino (derecha).
    sqlx::raw_sql(sqlx::AssertSqlSafe(script.sql.clone()))
        .execute(&right.pool)
        .await
        .expect("aplicar script de sincronización");

    // El esquema y los datos deben quedar idénticos al origen.
    let left_final = left.schema().await;
    let right_final = right.schema().await;
    let schema_diff = diff_schemas(&left_final, &right_final);
    assert!(
        schema_diff.is_equal(),
        "quedaron cambios de esquema: {:?}",
        schema_diff.changes
    );

    let (stats, collected) = collect_diff(&left, &right, "items", DataDiffOptions::default()).await;
    assert_eq!(stats.identical_rows, 1000);
    assert_eq!(stats.left_only, 0);
    assert_eq!(stats.right_only, 0);
    assert_eq!(stats.modified, 0);
    assert_eq!(stats.total_left, 1000);
    assert_eq!(stats.total_right, 1000);
    assert!(collected.samples.is_empty());

    // Un segundo script ya no necesita ninguna sentencia.
    let plan_final = build_plan(
        "main",
        &left.table("items").await,
        "main",
        &right.table("items").await,
        DataDiffOptions::default(),
    )
    .expect("plan final");
    let script_final = generate_sync_script(
        &left_final,
        &right_final,
        &plan_final,
        &[],
        &SyncOptions::default(),
    )
    .expect("script final");
    assert!(
        script_final.is_empty(),
        "el script final no debería tener sentencias:\n{}",
        script_final.sql
    );

    left.close().await;
    right.close().await;
}
