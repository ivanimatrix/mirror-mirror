use super::common::*;
use crate::db::diff::data_diff::RowDiff;
use crate::db::diff::sync_gen::{
    generate_ddl_script, generate_sync_script, SyncDirection, SyncOptions,
};
use crate::db::model::{CanonicalType, DbEngine, Index, SchemaMeta};

#[test]
fn ddl_crea_tabla_con_tipos_claves_e_indices() {
    let script = generate_ddl_script(
        &users_schema(DbEngine::Postgres, "public"),
        &empty_schema(DbEngine::Postgres, "public"),
        &SyncOptions::default(),
    )
    .expect("DDL PostgreSQL");
    assert!(script.sql.contains(r#"CREATE TABLE "public"."users" ("#));
    assert!(script.sql.contains(r#""id" BIGINT NOT NULL"#));
    assert!(script.sql.contains(r#""email" VARCHAR(255) NOT NULL"#));
    assert!(script
        .sql
        .contains(r#""active" BOOLEAN NOT NULL DEFAULT true"#));
    assert!(script.sql.contains(r#""created" TIMESTAMPTZ"#));
    assert!(script.sql.contains(r#"PRIMARY KEY ("id")"#));
    assert!(script
        .sql
        .contains(r#"CREATE UNIQUE INDEX "ux_users_email" ON "public"."users" ("email");"#));

    let script = generate_ddl_script(
        &users_schema(DbEngine::MySql, "app"),
        &empty_schema(DbEngine::MySql, "app"),
        &SyncOptions::default(),
    )
    .expect("DDL MySQL");
    assert!(script.sql.contains("CREATE TABLE `app`.`users` ("));
    assert!(script.sql.contains("`id` BIGINT NOT NULL"));
    assert!(script.sql.contains("`email` VARCHAR(255) NOT NULL"));
    assert!(script
        .sql
        .contains("`active` BOOLEAN NOT NULL DEFAULT true"));
    assert!(script.sql.contains("`created` DATETIME(6)"));
    assert!(script
        .sql
        .contains("CREATE UNIQUE INDEX `ux_users_email` ON `app`.`users` (`email`);"));

    let script = generate_ddl_script(
        &users_schema(DbEngine::Sqlite, "main"),
        &empty_schema(DbEngine::Sqlite, "main"),
        &SyncOptions::default(),
    )
    .expect("DDL SQLite");
    assert!(script.sql.contains(r#"CREATE TABLE "main"."users" ("#));
    assert!(script.sql.contains(r#""id" INTEGER NOT NULL"#));
    assert!(script.sql.contains(r#""email" TEXT NOT NULL"#));
    assert!(script
        .sql
        .contains(r#""active" INTEGER NOT NULL DEFAULT true"#));
    assert!(script.sql.contains(r#""created" TEXT"#));
}

fn alter_source(engine: DbEngine, schema_name: &str) -> SchemaMeta {
    schema(
        engine,
        schema_name,
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("name", 2, CanonicalType::Varchar(Some(100)), false, 0, None),
                col("active", 3, CanonicalType::Boolean, false, 0, Some("false")),
                col(
                    "email",
                    4,
                    CanonicalType::Varchar(Some(255)),
                    false,
                    0,
                    Some("'sin@correo'"),
                ),
            ],
            Vec::new(),
            Vec::new(),
        )],
    )
}

fn alter_target(engine: DbEngine, schema_name: &str) -> SchemaMeta {
    schema(
        engine,
        schema_name,
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("name", 2, CanonicalType::Text, true, 0, None),
                col("active", 3, CanonicalType::Boolean, false, 0, None),
                col("legacy", 4, CanonicalType::Text, true, 0, None),
            ],
            Vec::new(),
            Vec::new(),
        )],
    )
}

#[test]
fn ddl_altera_columnas_agregadas_eliminadas_y_modificadas() {
    let script = generate_ddl_script(
        &alter_source(DbEngine::Postgres, "public"),
        &alter_target(DbEngine::Postgres, "public"),
        &SyncOptions::default(),
    )
    .expect("ALTER PostgreSQL");
    assert!(script
        .sql
        .contains(r#"ALTER TABLE "public"."users" DROP COLUMN "legacy";"#));
    assert!(script.sql.contains(
        r#"ALTER TABLE "public"."users" ADD COLUMN "email" VARCHAR(255) NOT NULL DEFAULT 'sin@correo';"#
    ));
    assert!(script
        .sql
        .contains(r#"ALTER TABLE "public"."users" ALTER COLUMN "name" TYPE VARCHAR(100);"#));
    assert!(script
        .sql
        .contains(r#"ALTER TABLE "public"."users" ALTER COLUMN "name" SET NOT NULL;"#));
    assert!(script
        .sql
        .contains(r#"ALTER TABLE "public"."users" ALTER COLUMN "active" SET DEFAULT false;"#));

    let script = generate_ddl_script(
        &alter_source(DbEngine::MySql, "app"),
        &alter_target(DbEngine::MySql, "app"),
        &SyncOptions::default(),
    )
    .expect("ALTER MySQL");
    assert!(script
        .sql
        .contains("ALTER TABLE `app`.`users` DROP COLUMN `legacy`;"));
    assert!(script.sql.contains(
        "ALTER TABLE `app`.`users` ADD COLUMN `email` VARCHAR(255) NOT NULL DEFAULT 'sin@correo';"
    ));
    assert!(script
        .sql
        .contains("ALTER TABLE `app`.`users` MODIFY COLUMN `name` VARCHAR(100) NOT NULL;"));
    assert!(script.sql.contains(
        "ALTER TABLE `app`.`users` MODIFY COLUMN `active` BOOLEAN NOT NULL DEFAULT false;"
    ));
}

#[test]
fn ddl_reconstruye_tabla_sqlite_para_cambios_de_tipo() {
    let script = generate_ddl_script(
        &alter_source(DbEngine::Sqlite, "main"),
        &alter_target(DbEngine::Sqlite, "main"),
        &SyncOptions::default(),
    )
    .expect("ALTER SQLite");

    assert!(script
        .sql
        .contains(r#"CREATE TABLE "main"."users__sync_new" ("#));
    assert!(script.sql.contains(
        r#"INSERT INTO "main"."users__sync_new" ("id", "name", "active") SELECT "id", "name", "active" FROM "main"."users";"#
    ));
    assert!(script.sql.contains(r#"DROP TABLE "main"."users";"#));
    assert!(script
        .sql
        .contains(r#"ALTER TABLE "users__sync_new" RENAME TO "users";"#));
    assert!(script
        .warnings
        .iter()
        .any(|warning| warning.contains("se reconstruye")));
}

#[test]
fn ddl_elimina_tablas_e_indices_sobrantes() {
    let source = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("name", 2, CanonicalType::Text, false, 0, None),
            ],
            vec![Index {
                name: "ix_users_name".to_string(),
                unique: false,
                columns: vec!["name".to_string()],
                partial: false,
            }],
            Vec::new(),
        )],
    );
    let target = schema(
        DbEngine::Postgres,
        "public",
        vec![
            table(
                "users",
                vec![
                    col("id", 1, CanonicalType::Int64, false, 1, None),
                    col("name", 2, CanonicalType::Text, false, 0, None),
                ],
                vec![Index {
                    name: "ix_users_old".to_string(),
                    unique: false,
                    columns: vec!["name".to_string()],
                    partial: false,
                }],
                Vec::new(),
            ),
            table(
                "legacy",
                vec![col("id", 1, CanonicalType::Int64, false, 1, None)],
                Vec::new(),
                Vec::new(),
            ),
        ],
    );

    let script = generate_ddl_script(&source, &target, &SyncOptions::default())
        .expect("DDL con tablas sobrantes");
    assert!(script
        .sql
        .contains(r#"DROP TABLE IF EXISTS "public"."legacy";"#));
    assert!(script
        .sql
        .contains(r#"DROP INDEX IF EXISTS "public"."ix_users_old";"#));
    assert!(script
        .sql
        .contains(r#"CREATE INDEX "ix_users_name" ON "public"."users" ("name");"#));
    assert!(script
        .warnings
        .iter()
        .any(|warning| warning.contains("legacy")));
}

#[test]
fn ddl_advierte_de_indice_parcial() {
    let source = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("email", 2, CanonicalType::Text, false, 0, None),
            ],
            vec![Index {
                name: "ux_users_email".to_string(),
                unique: true,
                columns: vec!["email".to_string()],
                partial: true,
            }],
            Vec::new(),
        )],
    );
    let script = generate_ddl_script(
        &source,
        &empty_schema(DbEngine::Postgres, "public"),
        &SyncOptions::default(),
    )
    .expect("DDL con índice parcial");
    assert!(!script.sql.contains("CREATE UNIQUE INDEX"));
    assert!(script
        .warnings
        .iter()
        .any(|warning| warning.contains("parcial")));
}

#[test]
fn sync_script_combina_ddl_y_dml_en_una_transaccion() {
    let left = users_schema(DbEngine::Postgres, "public");
    let right = empty_schema(DbEngine::Postgres, "public");
    let plan = users_plan();
    let diffs = vec![RowDiff::LeftOnly(users_row(1, "n", true, ts()))];

    let script = generate_sync_script(&left, &right, &plan, &diffs, &SyncOptions::default())
        .expect("script combinado");
    assert_eq!(script.sql.matches("BEGIN;").count(), 1);
    assert_eq!(script.sql.matches("COMMIT;").count(), 1);
    let ddl = script.sql.find("CREATE TABLE").expect("DDL");
    let dml = script.sql.find("INSERT INTO").expect("DML");
    assert!(ddl < dml);

    let options = SyncOptions {
        direction: SyncDirection::RightToLeft,
        ..SyncOptions::default()
    };
    let left = empty_schema(DbEngine::Postgres, "public");
    let right = users_schema(DbEngine::Postgres, "public");
    let diffs = vec![RowDiff::RightOnly(users_row(2, "r", false, ts()))];
    let script =
        generate_sync_script(&left, &right, &plan, &diffs, &options).expect("script inverso");
    assert!(script.sql.contains("CREATE TABLE"));
    assert!(script.sql.contains("INSERT INTO"));
    assert!(script.sql.contains("'r'"));

    let options = SyncOptions {
        include_ddl: false,
        ..SyncOptions::default()
    };
    let left = users_schema(DbEngine::Postgres, "public");
    let right = empty_schema(DbEngine::Postgres, "public");
    let script = generate_sync_script(
        &left,
        &right,
        &plan,
        &[RowDiff::LeftOnly(users_row(3, "s", true, ts()))],
        &options,
    )
    .expect("script solo DML");
    assert!(!script.sql.contains("CREATE TABLE"));
    assert!(script.sql.contains("INSERT INTO"));
}

#[test]
fn escapa_identificadores_por_dialecto() {
    let source = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            r#"a"b"#,
            vec![col(r#"c"d"#, 1, CanonicalType::Int64, false, 1, None)],
            Vec::new(),
            Vec::new(),
        )],
    );
    let script = generate_ddl_script(
        &source,
        &empty_schema(DbEngine::Postgres, "public"),
        &SyncOptions::default(),
    )
    .expect("identificadores PostgreSQL");
    assert!(script.sql.contains(r#"CREATE TABLE "public"."a""b" ("#));
    assert!(script.sql.contains(r#""c""d" BIGINT NOT NULL"#));

    let source = schema(
        DbEngine::MySql,
        "app",
        vec![table(
            "a`b",
            vec![col("c`d", 1, CanonicalType::Int64, false, 1, None)],
            Vec::new(),
            Vec::new(),
        )],
    );
    let script = generate_ddl_script(
        &source,
        &empty_schema(DbEngine::MySql, "app"),
        &SyncOptions::default(),
    )
    .expect("identificadores MySQL");
    assert!(script.sql.contains("CREATE TABLE `app`.`a``b` ("));
    assert!(script.sql.contains("`c``d` BIGINT NOT NULL"));
}

#[test]
fn ddl_omite_default_entre_motores() {
    let source = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col(
                    "created",
                    2,
                    CanonicalType::TimestampUtc,
                    false,
                    0,
                    Some("now()"),
                ),
            ],
            Vec::new(),
            Vec::new(),
        )],
    );
    let script = generate_ddl_script(
        &source,
        &empty_schema(DbEngine::MySql, "app"),
        &SyncOptions::default(),
    )
    .expect("DDL cross-engine");
    assert!(!script.sql.contains("now()"));
    assert!(script
        .warnings
        .iter()
        .any(|warning| warning.contains("Se omitió el DEFAULT")));
}

#[test]
fn ddl_suelta_indices_antes_de_eliminar_columnas() {
    let source = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![col("id", 1, CanonicalType::Int64, false, 1, None)],
            Vec::new(),
            Vec::new(),
        )],
    );
    let target = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("legacy", 2, CanonicalType::Text, true, 0, None),
            ],
            vec![Index {
                name: "ix_legacy".to_string(),
                unique: false,
                columns: vec!["legacy".to_string()],
                partial: false,
            }],
            Vec::new(),
        )],
    );
    let script = generate_ddl_script(&source, &target, &SyncOptions::default())
        .expect("DDL con índice eliminado");
    let drop_index = script
        .sql
        .find(r#"DROP INDEX IF EXISTS "public"."ix_legacy";"#)
        .expect("DROP INDEX");
    let drop_column = script
        .sql
        .find(r#"DROP COLUMN "legacy";"#)
        .expect("DROP COLUMN");
    assert!(drop_index < drop_column);
    assert_eq!(
        script
            .sql
            .matches(r#"DROP INDEX IF EXISTS "public"."ix_legacy";"#)
            .count(),
        1
    );

    let source = schema(
        DbEngine::Sqlite,
        "main",
        vec![table(
            "users",
            vec![col("id", 1, CanonicalType::Int64, false, 1, None)],
            Vec::new(),
            Vec::new(),
        )],
    );
    let target = schema(
        DbEngine::Sqlite,
        "main",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("legacy", 2, CanonicalType::Text, true, 0, None),
            ],
            vec![Index {
                name: "ix_legacy".to_string(),
                unique: false,
                columns: vec!["legacy".to_string()],
                partial: false,
            }],
            Vec::new(),
        )],
    );
    let script = generate_ddl_script(&source, &target, &SyncOptions::default())
        .expect("DDL SQLite con índice eliminado");
    assert!(script
        .sql
        .contains(r#"CREATE TABLE "main"."users__sync_new" ("#));
    assert!(!script.sql.contains("DROP COLUMN"));
}

#[tokio::test]
async fn ddl_sqlite_generado_se_ejecuta_y_reproduce_el_esquema() {
    use sqlx::sqlite::SqlitePoolOptions;
    use tokio_util::sync::CancellationToken;

    use crate::db::introspect::sqlite::SqliteIntrospector;
    use crate::db::SchemaIntrospector;

    let source = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("SQLite origen");
    let target = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("SQLite destino");

    sqlx::raw_sql(
        "CREATE TABLE users (\
            id INTEGER PRIMARY KEY, \
            email TEXT NOT NULL, \
            active INTEGER NOT NULL DEFAULT 1\
        ); \
        CREATE UNIQUE INDEX ux_users_email ON users(email);",
    )
    .execute(&source)
    .await
    .expect("esquema de origen");

    let source_meta = SqliteIntrospector::from_pool(source.clone())
        .introspect_schema("main", &CancellationToken::new())
        .await
        .expect("introspección de origen");
    let target_meta = SqliteIntrospector::from_pool(target.clone())
        .introspect_schema("main", &CancellationToken::new())
        .await
        .expect("introspección de destino");

    let script = generate_ddl_script(&source_meta, &target_meta, &SyncOptions::default())
        .expect("DDL SQLite");
    sqlx::raw_sql(sqlx::AssertSqlSafe(script.sql.clone()))
        .execute(&target)
        .await
        .expect("ejecutar DDL generado");

    let target_meta = SqliteIntrospector::from_pool(target.clone())
        .introspect_schema("main", &CancellationToken::new())
        .await
        .expect("introspección final");
    assert_eq!(source_meta.canonical_ddl(), target_meta.canonical_ddl());
}

#[tokio::test]
async fn ddl_sqlite_reconstruye_tabla_y_conserva_los_datos() {
    use sqlx::sqlite::SqlitePoolOptions;
    use tokio_util::sync::CancellationToken;

    use crate::db::introspect::sqlite::SqliteIntrospector;
    use crate::db::SchemaIntrospector;

    let source = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("SQLite origen");
    let target = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("SQLite destino");

    sqlx::raw_sql(
        "CREATE TABLE users (\
            id INTEGER PRIMARY KEY, \
            name TEXT NOT NULL, \
            active INTEGER NOT NULL DEFAULT 1\
        ); \
        CREATE INDEX ix_users_name ON users(name);",
    )
    .execute(&source)
    .await
    .expect("esquema de origen");
    sqlx::raw_sql(
        "CREATE TABLE users (\
            id INTEGER PRIMARY KEY, \
            name TEXT, \
            active INTEGER NOT NULL DEFAULT 1\
        ); \
        INSERT INTO users VALUES (1, 'ana', 1), (2, 'luis', 0);",
    )
    .execute(&target)
    .await
    .expect("esquema y datos de destino");

    let source_meta = SqliteIntrospector::from_pool(source.clone())
        .introspect_schema("main", &CancellationToken::new())
        .await
        .expect("introspección de origen");
    let target_meta = SqliteIntrospector::from_pool(target.clone())
        .introspect_schema("main", &CancellationToken::new())
        .await
        .expect("introspección de destino");

    let script = generate_ddl_script(&source_meta, &target_meta, &SyncOptions::default())
        .expect("DDL de reconstrucción");
    assert!(script.sql.contains("users__sync_new"));
    sqlx::raw_sql(sqlx::AssertSqlSafe(script.sql.clone()))
        .execute(&target)
        .await
        .expect("ejecutar reconstrucción");

    let target_meta = SqliteIntrospector::from_pool(target.clone())
        .introspect_schema("main", &CancellationToken::new())
        .await
        .expect("introspección final");
    assert_eq!(source_meta.canonical_ddl(), target_meta.canonical_ddl());

    let rows = sqlx::query_as::<_, (i64, String)>("SELECT id, name FROM users ORDER BY id")
        .fetch_all(&target)
        .await
        .expect("consultar datos conservados");
    assert_eq!(rows, vec![(1, "ana".to_string()), (2, "luis".to_string())]);
}
