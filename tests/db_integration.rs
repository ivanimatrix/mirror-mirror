//! Pruebas de integración con servicios SQL reales.
//!
//! Se activan solo cuando existe la variable de entorno correspondiente:
//! `MIRROR_TEST_PG_URL`, `MIRROR_TEST_MYSQL_URL` o `MIRROR_TEST_MARIADB_URL`.
//! Sin ellas se omiten, de modo que `cargo test` no depende de servicios
//! externos. El workflow de CI las configura en un job independiente.

use mirror_mirror::db::diff::{
    build_plan, diff_schemas, spawn_data_diff, DataDiffEvent, DataDiffOptions, DataDiffPlan,
    DataSide, DiffStats, RowDiff,
};
use mirror_mirror::db::model::{CanonicalType, DbEngine};
use mirror_mirror::db::{SchemaIntrospector, SchemaMeta};
use sqlx::mysql::{MySqlPool, MySqlPoolOptions};
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokio_util::sync::CancellationToken;

fn env_url(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|url| !url.trim().is_empty())
}

async fn collect_stats(
    left: DataSide,
    right: DataSide,
    plan: DataDiffPlan,
) -> (DiffStats, Vec<RowDiff>) {
    let (mut rx, handle) = spawn_data_diff(left, right, plan, CancellationToken::new());
    let mut stats = None;
    let mut samples = Vec::new();
    while let Some(event) = rx.recv().await {
        match event {
            DataDiffEvent::Chunk(chunk) => {
                for diff in chunk {
                    if samples.len() < 8 {
                        samples.push(diff);
                    }
                }
            }
            DataDiffEvent::Finished(value) => stats = Some(value),
            _ => {}
        }
    }
    let result = handle.await.expect("tarea de data diff").expect("diff");
    (stats.unwrap_or(result), samples)
}

fn table<'a>(meta: &'a SchemaMeta, name: &str) -> &'a mirror_mirror::db::Table {
    meta.tables
        .get(name)
        .unwrap_or_else(|| panic!("tabla '{name}' no introspeccionada"))
}

#[tokio::test]
async fn postgres_introspecta_tipos_claves_indices_y_blobs() {
    let Some(url) = env_url("MIRROR_TEST_PG_URL") else {
        eprintln!("skip: MIRROR_TEST_PG_URL no definida");
        return;
    };
    let pool: PgPool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("conectar PostgreSQL");
    let left = format!("mirror_mm_left_{}", std::process::id());
    let right = format!("mirror_mm_right_{}", std::process::id());
    let orders = format!("mirror_mm_orders_{}", std::process::id());
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {orders}, {left}, {right} CASCADE;
         CREATE TABLE {left} (
             id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
             email VARCHAR(120) COLLATE \"C\" NOT NULL,
             active BOOLEAN NOT NULL DEFAULT true,
             total NUMERIC(12,2) GENERATED ALWAYS AS (id * 2) STORED,
             payload BYTEA,
             CONSTRAINT ck_total CHECK (total >= 0),
             CONSTRAINT uq_email UNIQUE (email)
         );
         CREATE INDEX ix_lower_email ON {left} USING btree (lower(email)) INCLUDE (id) WHERE active;
         CREATE TABLE {orders} (
             id BIGINT PRIMARY KEY,
             email VARCHAR(120) NOT NULL,
             CONSTRAINT fk_orders_email FOREIGN KEY (email) REFERENCES {left}(email)
                 MATCH FULL DEFERRABLE INITIALLY DEFERRED
         );
         CREATE TABLE {right} (
             id BIGINT PRIMARY KEY,
             email VARCHAR(100) NOT NULL,
             active BOOLEAN NOT NULL DEFAULT false,
             total NUMERIC(12,2),
             payload BYTEA
         );
         INSERT INTO {left} (email, active, payload) VALUES
             ('a@example.com', true, decode(repeat('ab', 70000), 'hex')),
             ('b@example.com', true, decode(repeat('00', 10), 'hex')),
             ('c@example.com', false, NULL);
         INSERT INTO {right} (id, email, active, total, payload) VALUES
             (1, 'a@example.com', true, 2, decode(repeat('ac', 70000), 'hex')),
             (2, 'b@example.com', true, 4, decode(repeat('00', 10), 'hex')),
             (4, 'd@example.com', false, 8, NULL);"
    )))
    .execute(&pool)
    .await
    .expect("crear esquema PostgreSQL");

    let introspector =
        mirror_mirror::db::introspect::postgres::PostgresIntrospector::new(pool.clone());
    let meta = introspector
        .introspect_schema("public", &CancellationToken::new())
        .await
        .expect("introspección PostgreSQL");

    let left_table = table(&meta, &left);
    assert!(left_table
        .columns
        .iter()
        .any(|column| column.name == "id" && column.is_primary_key()));
    assert!(left_table
        .extras
        .column_meta
        .get("id")
        .is_some_and(|meta| meta.identity.is_some()));
    assert!(left_table
        .extras
        .column_meta
        .get("total")
        .is_some_and(|meta| meta.generated.is_some()));
    assert!(!left_table.extras.checks.is_empty());
    let index = left_table
        .indexes
        .values()
        .find(|index| index.name.starts_with("ix_lower_email"))
        .expect("índice por expresión");
    assert!(index.is_partial());
    assert!(!index.include.is_empty());
    assert!(index
        .columns
        .iter()
        .any(|column| column.expression.is_some()));
    let orders_table = table(&meta, &orders);
    let fk = orders_table
        .constraints
        .values()
        .find(|constraint| constraint.name.starts_with("fk_orders_email"))
        .expect("FK");
    assert!(fk.deferrable && fk.initially_deferred);
    assert_eq!(fk.match_type.as_deref(), Some("FULL"));

    let plan = build_plan(
        "public",
        left_table,
        "public",
        table(&meta, &right),
        DataDiffOptions::default(),
    )
    .expect("plan PostgreSQL");
    let (stats, samples) = collect_stats(
        DataSide::Postgres(pool.clone()),
        DataSide::Postgres(pool.clone()),
        plan,
    )
    .await;
    assert_eq!(stats.left_only, 1);
    assert_eq!(stats.right_only, 1);
    assert_eq!(stats.modified, 1);
    assert!(samples
        .iter()
        .any(|diff| matches!(diff, RowDiff::Modified { .. })));

    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {orders}, {left}, {right} CASCADE;"
    )))
    .execute(&pool)
    .await
    .expect("limpiar PostgreSQL");
    pool.close().await;
}

async fn mysql_family_test(env: &str, label: &str) {
    let Some(url) = env_url(env) else {
        eprintln!("skip: {env} no definida");
        return;
    };
    let pool: MySqlPool = MySqlPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .unwrap_or_else(|error| panic!("conectar {label}: {error}"));
    let left = format!("mirror_mm_left_{}", std::process::id());
    let right = format!("mirror_mm_right_{}", std::process::id());
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {left}, {right};
         CREATE TABLE {left} (
             id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
             email VARCHAR(120) NOT NULL,
             active TINYINT(1) NOT NULL DEFAULT 1,
             total BIGINT GENERATED ALWAYS AS (CHAR_LENGTH(email)) STORED,
             payload LONGBLOB,
             CONSTRAINT ck_email CHECK (CHAR_LENGTH(email) > 0),
             INDEX ix_email (email)
         );
         CREATE TABLE {right} (
             id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
             email VARCHAR(100) NOT NULL,
             active TINYINT(1) NOT NULL DEFAULT 0,
             total BIGINT,
             payload LONGBLOB
         );
         INSERT INTO {left} (email, active, payload) VALUES
             ('a@example.com', 1, REPEAT('ab', 70000)),
             ('b@example.com', 1, REPEAT('00', 10)),
             ('c@example.com', 0, NULL);
         INSERT INTO {right} (id, email, active, total, payload) VALUES
             (1, 'a@example.com', 1, 13, REPEAT('ac', 70000)),
             (2, 'b@example.com', 1, 13, REPEAT('00', 10)),
             (4, 'd@example.com', 0, 13, NULL);"
    )))
    .execute(&pool)
    .await
    .unwrap_or_else(|error| panic!("crear esquema {label}: {error}"));

    let database: String = sqlx::query_scalar("SELECT DATABASE()")
        .fetch_one(&pool)
        .await
        .expect("base de datos actual");
    let introspector = mirror_mirror::db::introspect::mysql::MySqlIntrospector::new(pool.clone());
    let meta = introspector
        .introspect_schema(&database, &CancellationToken::new())
        .await
        .unwrap_or_else(|error| panic!("introspección {label}: {error}"));

    let left_table = table(&meta, &left);
    let id = left_table
        .columns
        .iter()
        .find(|column| column.name == "id")
        .expect("columna id");
    assert!(matches!(id.data_type, CanonicalType::UnsignedInt64));
    assert!(left_table
        .extras
        .column_meta
        .get("id")
        .is_some_and(|meta| meta.auto_increment));
    assert!(left_table
        .extras
        .column_meta
        .get("total")
        .is_some_and(|meta| meta.generated.is_some()));
    if !left_table
        .extras
        .unverified
        .iter()
        .any(|feature| feature.contains("CHECK"))
    {
        assert!(!left_table.extras.checks.is_empty());
    }

    let plan = build_plan(
        &database,
        left_table,
        &database,
        table(&meta, &right),
        DataDiffOptions::default(),
    )
    .expect("plan MySQL");
    let (stats, _) = collect_stats(
        DataSide::MySql(pool.clone()),
        DataSide::MySql(pool.clone()),
        plan,
    )
    .await;
    assert_eq!(stats.left_only, 1);
    assert_eq!(stats.right_only, 1);
    assert_eq!(stats.modified, 1);

    // Diff de esquema entre las dos tablas dentro del mismo esquema.
    let left_meta = SchemaMeta {
        engine: DbEngine::MySql,
        schema: database.clone(),
        tables: [(left.clone(), left_table.clone())].into_iter().collect(),
    };
    let right_meta = SchemaMeta {
        engine: DbEngine::MySql,
        schema: database.clone(),
        tables: [(right.clone(), table(&meta, &right).clone())]
            .into_iter()
            .collect(),
    };
    assert!(!diff_schemas(&left_meta, &right_meta).is_equal());

    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {left}, {right};"
    )))
    .execute(&pool)
    .await
    .unwrap_or_else(|error| panic!("limpiar {label}: {error}"));
    pool.close().await;
}

#[tokio::test]
async fn mysql_introspecta_tipos_claves_indices_y_blobs() {
    mysql_family_test("MIRROR_TEST_MYSQL_URL", "MySQL").await;
}

#[tokio::test]
async fn mariadb_introspecta_tipos_claves_indices_y_blobs() {
    mysql_family_test("MIRROR_TEST_MARIADB_URL", "MariaDB").await;
}

fn profile_from_url(engine: DbEngine, url: &str) -> mirror_mirror::db::DbProfile {
    let parsed = url::Url::parse(url).expect("URL SQL válida");
    let mut profile = mirror_mirror::db::DbProfile::new("it", "integración", engine);
    profile.host = parsed.host_str().unwrap_or("127.0.0.1").to_string();
    profile.port = parsed.port().unwrap_or(if engine == DbEngine::Postgres {
        5432
    } else {
        3306
    });
    profile.user = parsed.username().to_string();
    profile.password = parsed.password().map(str::to_string);
    profile.database = parsed.path().trim_start_matches('/').to_string();
    profile.ssl_mode = Some("disable".to_string());
    profile
}

#[tokio::test]
async fn postgres_aplica_y_verifica_rollback() {
    let Some(url) = env_url("MIRROR_TEST_PG_URL") else {
        eprintln!("skip: MIRROR_TEST_PG_URL no definida");
        return;
    };
    let profile = profile_from_url(DbEngine::Postgres, &url);
    let cancel = CancellationToken::new();
    let pool = mirror_mirror::db::DbPool::connect_write(&profile, &cancel)
        .await
        .expect("pool PostgreSQL de escritura");
    let ok_table = format!("mirror_mm_apply_ok_{}", std::process::id());
    let bad_table = format!("mirror_mm_apply_bad_{}", std::process::id());
    let script = format!(
        "BEGIN;\nCREATE TABLE {ok_table} (id INTEGER);\nINSERT INTO {ok_table} VALUES (1);\nCOMMIT;\n"
    );
    let outcome = pool.execute_script(&script, &cancel).await;
    assert!(outcome.is_success(), "{}", outcome.describe());
    assert_eq!(outcome.executed, 2);

    let script = format!(
        "BEGIN;\nCREATE TABLE {bad_table} (id INTEGER);\nINSERT INTO tabla_que_no_existe VALUES (1);\nCOMMIT;\n"
    );
    let outcome = pool.execute_script(&script, &cancel).await;
    assert_eq!(outcome.status, mirror_mirror::db::ApplyStatus::Failed);
    assert_eq!(outcome.failed_statement, Some(2));
    assert_eq!(outcome.rolled_back, Some(true), "{}", outcome.describe());

    let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
        .bind(&bad_table)
        .fetch_one(pool.postgres().expect("pool PostgreSQL"))
        .await
        .expect("consultar tabla");
    assert!(exists.is_none(), "el CREATE debió revertirse");

    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {ok_table}, {bad_table} CASCADE;"
    )))
    .execute(pool.postgres().expect("pool PostgreSQL"))
    .await
    .expect("limpiar PostgreSQL");
    drop(pool);
}

#[tokio::test]
async fn mysql_aplica_y_no_promete_rollback() {
    mysql_apply_test("MIRROR_TEST_MYSQL_URL", "MySQL").await;
}

#[tokio::test]
async fn mariadb_aplica_y_no_promete_rollback() {
    mysql_apply_test("MIRROR_TEST_MARIADB_URL", "MariaDB").await;
}

async fn mysql_apply_test(env: &str, label: &str) {
    let Some(url) = env_url(env) else {
        eprintln!("skip: {env} no definida");
        return;
    };
    let profile = profile_from_url(DbEngine::MySql, &url);
    let cancel = CancellationToken::new();
    let pool = mirror_mirror::db::DbPool::connect_write(&profile, &cancel)
        .await
        .unwrap_or_else(|error| panic!("pool {label} de escritura: {error}"));
    let table = format!("mirror_mm_apply_{}", std::process::id());
    let script = format!(
        "BEGIN;\nCREATE TABLE {table} (id INTEGER);\nINSERT INTO tabla_que_no_existe VALUES (1);\nCOMMIT;\n"
    );
    let outcome = pool.execute_script(&script, &cancel).await;
    assert_eq!(outcome.status, mirror_mirror::db::ApplyStatus::Failed);
    assert!(outcome.implicit_commits);
    assert_eq!(
        outcome.rolled_back,
        None,
        "MySQL no debe afirmar rollback: {}",
        outcome.describe()
    );

    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE IF EXISTS {table};"
    )))
    .execute(pool.mysql().expect("pool MySQL"))
    .await
    .unwrap_or_else(|error| panic!("limpiar {label}: {error}"));
    drop(pool);
}
