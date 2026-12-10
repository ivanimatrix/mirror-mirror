use super::common::*;
use crate::db::diff::data_diff::RowDiff;
use crate::db::diff::sync_gen::{
    generate_ddl_script, generate_sync_script, SyncDirection, SyncOptions,
};
use crate::db::model::{CanonicalType, DbEngine, Index, IndexColumn, IndexOrigin, SchemaMeta};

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
    assert!(script.sql.contains("`created` TIMESTAMP(6)"));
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
                columns: vec![IndexColumn::column("name")],
                predicate: None,
                method: None,
                include: Vec::new(),
                origin: IndexOrigin::Index,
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
                    columns: vec![IndexColumn::column("name")],
                    predicate: None,
                    method: None,
                    include: Vec::new(),
                    origin: IndexOrigin::Index,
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
fn ddl_recrea_indice_parcial() {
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
                columns: vec![IndexColumn::column("email")],
                predicate: Some("email IS NOT NULL".to_string()),
                method: None,
                include: Vec::new(),
                origin: IndexOrigin::Index,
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
    assert!(script.sql.contains("CREATE UNIQUE INDEX"));
    assert!(script.sql.contains("WHERE email IS NOT NULL"));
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
                columns: vec![IndexColumn::column("legacy")],
                predicate: None,
                method: None,
                include: Vec::new(),
                origin: IndexOrigin::Index,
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
                columns: vec![IndexColumn::column("legacy")],
                predicate: None,
                method: None,
                include: Vec::new(),
                origin: IndexOrigin::Index,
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

#[test]
fn ddl_refleja_autoincremento_collation_generadas_y_checks() {
    use crate::db::model::{CheckConstraint, ColumnMeta, GeneratedColumn, TableExtras};

    let mut source_table = table(
        "orders",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col(
                "email",
                2,
                CanonicalType::Varchar(Some(120)),
                false,
                0,
                None,
            ),
            col(
                "price",
                3,
                CanonicalType::Decimal {
                    precision: Some(10),
                    scale: Some(2),
                },
                false,
                0,
                None,
            ),
            col(
                "total",
                4,
                CanonicalType::Decimal {
                    precision: Some(12),
                    scale: Some(2),
                },
                true,
                0,
                None,
            ),
        ],
        Vec::new(),
        Vec::new(),
    );
    source_table.extras = TableExtras {
        column_meta: [
            (
                "id".to_string(),
                ColumnMeta {
                    auto_increment: true,
                    ..ColumnMeta::default()
                },
            ),
            (
                "email".to_string(),
                ColumnMeta {
                    collation: Some("utf8mb4_bin".to_string()),
                    ..ColumnMeta::default()
                },
            ),
            (
                "total".to_string(),
                ColumnMeta {
                    generated: Some(GeneratedColumn {
                        expression: "price * 2".to_string(),
                        stored: true,
                    }),
                    ..ColumnMeta::default()
                },
            ),
        ]
        .into_iter()
        .collect(),
        checks: [(
            "ck_total".to_string(),
            CheckConstraint {
                name: "ck_total".to_string(),
                expression: "total >= 0".to_string(),
                enforced: true,
            },
        )]
        .into_iter()
        .collect(),
        ..TableExtras::default()
    };

    let source = schema(DbEngine::MySql, "app", vec![source_table]);
    let script = generate_ddl_script(
        &source,
        &empty_schema(DbEngine::MySql, "app"),
        &SyncOptions::default(),
    )
    .expect("DDL avanzado");

    assert!(script.sql.contains("`id` BIGINT NOT NULL AUTO_INCREMENT"));
    assert!(script.sql.contains("COLLATE utf8mb4_bin"));
    assert!(script
        .sql
        .contains("GENERATED ALWAYS AS (price * 2) STORED"));
    assert!(script
        .sql
        .contains("CONSTRAINT `ck_total` CHECK (total >= 0)"));
}

#[test]
fn ddl_recrea_indices_por_expresion_parciales_e_include() {
    let mut source_table = table(
        "users",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("email", 2, CanonicalType::Text, false, 0, None),
        ],
        vec![Index {
            name: "ix_lower_email".to_string(),
            unique: false,
            columns: vec![IndexColumn::expression("lower(email)")],
            predicate: Some("email IS NOT NULL".to_string()),
            method: Some("btree".to_string()),
            include: vec!["id".to_string()],
            origin: IndexOrigin::Index,
        }],
        Vec::new(),
    );
    source_table.extras = crate::db::model::TableExtras::default();
    let source = schema(DbEngine::Postgres, "public", vec![source_table]);
    let script = generate_ddl_script(
        &source,
        &empty_schema(DbEngine::Postgres, "public"),
        &SyncOptions::default(),
    )
    .expect("DDL con índice avanzado");
    assert!(script
        .sql
        .contains("CREATE INDEX \"ix_lower_email\" ON \"public\".\"users\" ((lower(email))) INCLUDE (\"id\") WHERE email IS NOT NULL;"));
}

#[test]
fn plan_crea_tablas_respetando_dependencias() {
    use crate::db::diff::{plan_ddl, RiskLevel};
    use crate::db::model::{Constraint, TableExtras};

    let parent = table(
        "parent",
        vec![col("id", 1, CanonicalType::Int64, false, 1, None)],
        Vec::new(),
        Vec::new(),
    );
    let mut child = table(
        "child",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("parent_id", 2, CanonicalType::Int64, false, 0, None),
        ],
        Vec::new(),
        Vec::new(),
    );
    child.extras = TableExtras::default();
    child.constraints.insert(
        "fk_child_parent".to_string(),
        Constraint {
            name: "fk_child_parent".to_string(),
            columns: vec!["parent_id".to_string()],
            referenced_table: "parent".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_delete: None,
            on_update: None,
            match_type: None,
            deferrable: false,
            initially_deferred: false,
        },
    );
    let source = schema(DbEngine::Postgres, "public", vec![parent, child]);
    let plan = plan_ddl(&source, &empty_schema(DbEngine::Postgres, "public"))
        .expect("plan con dependencias");
    let create_parent = plan
        .operations
        .iter()
        .position(|operation| operation.sql.contains("CREATE TABLE \"public\".\"parent\""))
        .expect("crear parent");
    let create_child = plan
        .operations
        .iter()
        .position(|operation| operation.sql.contains("CREATE TABLE \"public\".\"child\""))
        .expect("crear child");
    assert!(create_parent < create_child);
    assert!(plan
        .operations
        .iter()
        .all(|operation| operation.risk == RiskLevel::Safe));
}

#[test]
fn plan_resuelve_ciclos_de_claves_foraneas() {
    use crate::db::diff::{plan_ddl, RiskLevel};

    let mut a = table(
        "a",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("b_id", 2, CanonicalType::Int64, false, 0, None),
        ],
        Vec::new(),
        Vec::new(),
    );
    a.constraints.insert(
        "fk_a_b".to_string(),
        crate::db::model::Constraint {
            name: "fk_a_b".to_string(),
            columns: vec!["b_id".to_string()],
            referenced_table: "b".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_delete: None,
            on_update: None,
            match_type: None,
            deferrable: false,
            initially_deferred: false,
        },
    );
    let mut b = table(
        "b",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("a_id", 2, CanonicalType::Int64, false, 0, None),
        ],
        Vec::new(),
        Vec::new(),
    );
    b.constraints.insert(
        "fk_b_a".to_string(),
        crate::db::model::Constraint {
            name: "fk_b_a".to_string(),
            columns: vec!["a_id".to_string()],
            referenced_table: "a".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_delete: None,
            on_update: None,
            match_type: None,
            deferrable: false,
            initially_deferred: false,
        },
    );
    let source = schema(DbEngine::Postgres, "public", vec![a, b]);
    let plan =
        plan_ddl(&source, &empty_schema(DbEngine::Postgres, "public")).expect("plan con ciclo");
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("ciclo")));
    let creates = plan
        .operations
        .iter()
        .filter(|operation| operation.sql.starts_with("CREATE TABLE"))
        .collect::<Vec<_>>();
    assert_eq!(creates.len(), 2);
    assert!(creates
        .iter()
        .all(|operation| !operation.sql.contains("FOREIGN KEY")));
    let alters = plan
        .operations
        .iter()
        .filter(|operation| {
            operation.sql.starts_with("ALTER TABLE") && operation.sql.contains("FOREIGN KEY")
        })
        .count();
    assert_eq!(alters, 2);
    assert!(plan
        .operations
        .iter()
        .all(|operation| operation.risk == RiskLevel::Safe));
}

#[test]
fn plan_elimina_dependientes_antes_que_referenciados() {
    use crate::db::diff::plan_ddl;
    use crate::db::model::Constraint;

    let parent = table(
        "parent",
        vec![col("id", 1, CanonicalType::Int64, false, 1, None)],
        Vec::new(),
        Vec::new(),
    );
    let mut child = table(
        "child",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("parent_id", 2, CanonicalType::Int64, false, 0, None),
        ],
        Vec::new(),
        Vec::new(),
    );
    child.constraints.insert(
        "fk_child_parent".to_string(),
        Constraint {
            name: "fk_child_parent".to_string(),
            columns: vec!["parent_id".to_string()],
            referenced_table: "parent".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_delete: None,
            on_update: None,
            match_type: None,
            deferrable: false,
            initially_deferred: false,
        },
    );
    let target = schema(DbEngine::Postgres, "public", vec![parent, child]);
    let plan = plan_ddl(&empty_schema(DbEngine::Postgres, "public"), &target)
        .expect("plan de eliminación");
    let drop_child = plan
        .operations
        .iter()
        .position(|operation| {
            operation
                .sql
                .contains("DROP TABLE IF EXISTS \"public\".\"child\"")
        })
        .expect("drop child");
    let drop_parent = plan
        .operations
        .iter()
        .position(|operation| {
            operation
                .sql
                .contains("DROP TABLE IF EXISTS \"public\".\"parent\"")
        })
        .expect("drop parent");
    assert!(drop_child < drop_parent);
    assert!(plan.operations.iter().any(|operation| {
        operation.risk == crate::db::diff::RiskLevel::Destructive
            && operation.description.contains("parent")
    }));
}

#[test]
fn plan_clasifica_columnas_e_indices_y_marca_manuales() {
    use crate::db::diff::{plan_ddl, RiskLevel};
    use crate::db::model::IndexOrigin;

    let source = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col("name", 2, CanonicalType::Text, false, 0, None),
                col("email", 3, CanonicalType::Text, true, 0, None),
            ],
            vec![Index {
                name: "ix_email".to_string(),
                unique: false,
                columns: vec![IndexColumn::column("email")],
                predicate: None,
                method: None,
                include: Vec::new(),
                origin: IndexOrigin::Index,
            }],
            Vec::new(),
        )],
    );
    let target = schema(
        DbEngine::Postgres,
        "public",
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 0, None),
                col("legacy", 2, CanonicalType::Text, true, 1, None),
            ],
            Vec::new(),
            Vec::new(),
        )],
    );
    let plan = plan_ddl(&source, &target).expect("plan de alteración");
    let counts = plan.risk_counts();
    assert!(counts.destructive >= 1, "debe eliminar 'legacy'");
    assert!(counts.unsupported >= 1, "debe marcar el cambio de PK");
    let description = plan
        .operations
        .iter()
        .map(|operation| operation.description.as_str())
        .collect::<Vec<_>>();
    assert!(description
        .iter()
        .any(|text| text.contains("Eliminar columna")));
    assert!(description
        .iter()
        .any(|text| text.contains("clave primaria")));
    assert!(plan
        .operations
        .iter()
        .all(|operation| operation.risk != RiskLevel::Destructive || !operation.sql.is_empty()));
}

#[test]
fn la_vista_previa_y_el_script_ejecutado_son_el_mismo_plan() {
    use crate::db::diff::{generate_ddl_script, plan_ddl};

    let source = users_schema(DbEngine::Postgres, "public");
    let target = empty_schema(DbEngine::Postgres, "public");
    let plan = plan_ddl(&source, &target).expect("plan");
    let script = generate_ddl_script(&source, &target, &SyncOptions::default()).expect("script");
    assert_eq!(plan.sql, script.sql);
    assert_eq!(plan.statements, script.statements);
    assert_eq!(plan.warnings, script.warnings);
}

#[test]
fn sqlite_resuelve_ciclos_sin_alter_table() {
    use crate::db::diff::plan_ddl;

    let mut a = table(
        "a",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("b_id", 2, CanonicalType::Int64, false, 0, None),
        ],
        Vec::new(),
        Vec::new(),
    );
    a.constraints.insert(
        "fk_a_b".to_string(),
        crate::db::model::Constraint {
            name: "fk_a_b".to_string(),
            columns: vec!["b_id".to_string()],
            referenced_table: "b".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_delete: None,
            on_update: None,
            match_type: None,
            deferrable: false,
            initially_deferred: false,
        },
    );
    let mut b = table(
        "b",
        vec![
            col("id", 1, CanonicalType::Int64, false, 1, None),
            col("a_id", 2, CanonicalType::Int64, false, 0, None),
        ],
        Vec::new(),
        Vec::new(),
    );
    b.constraints.insert(
        "fk_b_a".to_string(),
        crate::db::model::Constraint {
            name: "fk_b_a".to_string(),
            columns: vec!["a_id".to_string()],
            referenced_table: "a".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_delete: None,
            on_update: None,
            match_type: None,
            deferrable: false,
            initially_deferred: false,
        },
    );
    let source = schema(DbEngine::Sqlite, "main", vec![a, b]);
    let plan =
        plan_ddl(&source, &empty_schema(DbEngine::Sqlite, "main")).expect("plan SQLite con ciclo");
    assert!(plan
        .warnings
        .iter()
        .any(|warning| warning.contains("ciclo")));
    assert!(plan
        .operations
        .iter()
        .all(|operation| !operation.sql.starts_with("ALTER TABLE")));
    let creates = plan
        .operations
        .iter()
        .filter(|operation| operation.sql.starts_with("CREATE TABLE"))
        .collect::<Vec<_>>();
    assert_eq!(creates.len(), 2);
    assert!(creates
        .iter()
        .all(|operation| operation.sql.contains("FOREIGN KEY")));
}
