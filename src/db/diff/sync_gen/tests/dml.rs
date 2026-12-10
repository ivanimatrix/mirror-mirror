use super::common::*;
use crate::db::diff::data_diff::{
    DataDiffOptions, DataDiffPlan, DiffColumn, DiffMode, KeyColumn, RowDiff,
};
use crate::db::diff::sync_gen::{generate_dml_script, SyncOptions};
use crate::db::model::{CanonicalType, CanonicalValue, DbEngine};

#[test]
fn insert_agrupa_500_filas_por_lote() {
    let plan = users_plan();
    let diffs = (1..=500)
        .map(|id| RowDiff::LeftOnly(users_row(id, "n", true, ts())))
        .collect::<Vec<_>>();
    let script = generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
        .expect("script de 500 filas");

    assert_eq!(script.statements, 1);
    assert_eq!(script.sql.matches("INSERT INTO").count(), 1);
    assert_eq!(script.sql.matches(",\n    (").count(), 499);

    let diffs = (1..=501)
        .map(|id| RowDiff::LeftOnly(users_row(id, "n", true, ts())))
        .collect::<Vec<_>>();
    let script = generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
        .expect("script de 501 filas");
    assert_eq!(script.statements, 2);
    assert_eq!(script.sql.matches("INSERT INTO").count(), 2);
}

#[test]
fn escapa_texto_booleanos_fechas_y_nulos() {
    let plan = users_plan();
    let diffs = vec![
        RowDiff::LeftOnly(row(
            vec![CanonicalValue::Int(1)],
            vec![
                CanonicalValue::Int(1),
                CanonicalValue::Text("O'Brien".into()),
                CanonicalValue::Bool(true),
                CanonicalValue::TimestampMicros(ts()),
            ],
        )),
        RowDiff::LeftOnly(row(
            vec![CanonicalValue::Int(2)],
            vec![
                CanonicalValue::Int(2),
                CanonicalValue::Null,
                CanonicalValue::Bool(false),
                CanonicalValue::Null,
            ],
        )),
    ];

    let postgres = generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
        .expect("script PostgreSQL");
    assert!(postgres.sql.contains("'O''Brien'"));
    assert!(postgres.sql.contains("TRUE"));
    assert!(postgres.sql.contains("'2024-01-02 03:04:05.123456+00:00'"));
    assert!(postgres.sql.contains("NULL"));

    let mysql = generate_dml_script(&plan, &diffs, DbEngine::MySql, &SyncOptions::default())
        .expect("script MySQL");
    assert!(mysql.sql.contains(", 1, "));
    assert!(mysql.sql.contains(", 0, "));
}

#[test]
fn update_solo_cambia_columnas_modificadas() {
    let plan = users_plan();
    let diff = RowDiff::Modified {
        pk: vec![CanonicalValue::Int(7)].into_boxed_slice(),
        left: users_row(7, "nuevo", true, ts()),
        right: users_row(7, "viejo", true, ts()),
        diff_cols: vec![1],
    };

    let script = generate_dml_script(&plan, &[diff], DbEngine::Postgres, &SyncOptions::default())
        .expect("script de actualización");
    assert!(script
        .sql
        .contains(r#"UPDATE "main"."users" SET "name" = 'nuevo' WHERE "id" = 7;"#));
    assert!(!script.sql.contains(r#""active" = "#));
}

#[test]
fn delete_usa_clave_compuesta() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "users".to_string(),
        right_table: "users".to_string(),
        columns: vec![
            DiffColumn {
                name: "tenant".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "name".to_string(),
                left_type: CanonicalType::Text,
                right_type: CanonicalType::Text,
            },
        ],
        key: vec![
            KeyColumn {
                name: "tenant".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
                nullable: false,
            },
            KeyColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
                nullable: false,
            },
        ],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        vec![CanonicalValue::Int(1), CanonicalValue::Int(2)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::Int(2),
            CanonicalValue::Text("x".into()),
        ],
    );

    let script = generate_dml_script(
        &plan,
        &[RowDiff::RightOnly(row)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("script de borrado");
    assert!(script
        .sql
        .contains("DELETE FROM `main`.`users` WHERE `tenant` = 1 AND `id` = 2;"));
}

#[test]
fn omite_blob_grande_con_comentario() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "files".to_string(),
        right_table: "files".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "payload".to_string(),
                left_type: CanonicalType::Blob,
                right_type: CanonicalType::Blob,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::LargeBlob {
                byte_len: 100_000,
                hash: [7; 32],
            },
        ],
    );

    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::Sqlite,
        &SyncOptions::default(),
    )
    .expect("script con BLOB grande");
    assert!(script
        .sql
        .contains("-- OMITIDO: BLOB no transferible en pk=1 (columna payload)"));
    assert!(script
        .sql
        .contains(r#"INSERT INTO "main"."files" ("id") VALUES"#));
    assert!(!script.sql.contains(r#""payload""#));
    assert!(!script.warnings.is_empty());
}

#[test]
fn dml_formatea_date_time_y_timestamp_utc() {
    use chrono::TimeZone;

    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "eventos".to_string(),
        right_table: "eventos".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "fecha".to_string(),
                left_type: CanonicalType::Date,
                right_type: CanonicalType::Date,
            },
            DiffColumn {
                name: "hora".to_string(),
                left_type: CanonicalType::Time,
                right_type: CanonicalType::Time,
            },
            DiffColumn {
                name: "momento".to_string(),
                left_type: CanonicalType::TimestampUtc,
                right_type: CanonicalType::TimestampUtc,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let date = chrono::Utc
        .with_ymd_and_hms(2024, 1, 2, 0, 0, 0)
        .single()
        .expect("fecha")
        .timestamp_micros();
    let time = ((3 * 3600 + 4 * 60 + 5) as i64) * 1_000_000 + 123_456;
    let row = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::TimestampMicros(date),
            CanonicalValue::TimestampMicros(time),
            CanonicalValue::TimestampMicros(ts()),
        ],
    );

    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row.clone())],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("fechas PostgreSQL");
    assert!(script.sql.contains("'2024-01-02'"));
    assert!(script.sql.contains("'03:04:05.123456'"));
    assert!(script.sql.contains("'2024-01-02 03:04:05.123456+00:00'"));

    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("fechas MySQL");
    assert!(script.sql.contains("'2024-01-02 03:04:05.123456'"));
    assert!(!script.sql.contains("+00:00"));
}

#[test]
fn dml_formatea_time_fuera_del_rango_de_chrono() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "turnos".to_string(),
        right_table: "turnos".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "duracion".to_string(),
                left_type: CanonicalType::Time,
                right_type: CanonicalType::Time,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };

    let negative = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::TimestampMicros(-((3600 + 2 * 60 + 3) * 1_000_000 + 456)),
        ],
    );
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(negative)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("TIME negativo");
    assert!(script.sql.contains("'-01:02:03.000456'"));

    let long = row(
        vec![CanonicalValue::Int(2)],
        vec![
            CanonicalValue::Int(2),
            CanonicalValue::TimestampMicros((838 * 3600 + 59 * 60 + 58) * 1_000_000 + 999_999),
        ],
    );
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(long)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("TIME de 838 horas");
    assert!(script.sql.contains("'838:59:58.999999'"));
}

#[test]
fn mysql_escapa_barra_invertida_y_salto_de_linea() {
    let plan = users_plan();
    let row = users_row(1, "a\\b\nc'd", true, ts());
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("texto MySQL");
    assert!(script
        .sql
        .contains("CONVERT(X'615c620a632764' USING utf8mb4)"));
}

#[test]
fn dml_renderiza_blobs_pequenos_por_dialecto() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "files".to_string(),
        right_table: "files".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "data".to_string(),
                left_type: CanonicalType::Blob,
                right_type: CanonicalType::Blob,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::Bytes(vec![0xde, 0xad].into_boxed_slice()),
        ],
    );

    let postgres = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row.clone())],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("bytes PostgreSQL");
    assert!(postgres.sql.contains(r"decode('dead', 'hex')"));

    let sqlite = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row.clone())],
        DbEngine::Sqlite,
        &SyncOptions::default(),
    )
    .expect("bytes SQLite");
    assert!(sqlite.sql.contains("X'dead'"));

    let mysql = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("bytes MySQL");
    assert!(mysql.sql.contains("X'dead'"));
}

#[test]
fn dml_renderiza_floats_finitos_y_especiales() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "medidas".to_string(),
        right_table: "medidas".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "valor".to_string(),
                left_type: CanonicalType::Float64,
                right_type: CanonicalType::Float64,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let finite = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::FloatBits(crate::db::model::normalize_f64(1.5)),
        ],
    );
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(finite)],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("float finito");
    assert!(script.sql.contains("1.5"));

    let nan = row(
        vec![CanonicalValue::Int(2)],
        vec![
            CanonicalValue::Int(2),
            CanonicalValue::FloatBits(crate::db::model::normalize_f64(f64::NAN)),
        ],
    );
    let postgres = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(nan.clone())],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("NaN PostgreSQL");
    assert!(postgres.sql.contains("'NaN'::double precision"));

    let mysql = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(nan)],
        DbEngine::MySql,
        &SyncOptions::default(),
    );
    let error = mysql.expect_err("MySQL no puede representar NaN");
    assert!(error.to_string().contains("NaN"));
}

#[test]
fn fila_sin_columnas_insertables_se_omite() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "files".to_string(),
        right_table: "files".to_string(),
        columns: vec![DiffColumn {
            name: "payload".to_string(),
            left_type: CanonicalType::Blob,
            right_type: CanonicalType::Blob,
        }],
        key: Vec::new(),
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        Vec::new(),
        vec![CanonicalValue::LargeBlob {
            byte_len: 100_000,
            hash: [3; 32],
        }],
    );
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::Sqlite,
        &SyncOptions::default(),
    )
    .expect("fila solo con BLOB grande");
    assert!(script
        .sql
        .contains("-- OMITIDO: fila sin columnas insertables en pk="));
    assert!(script.is_empty());
}

#[test]
fn dml_sin_diferencias_solo_abre_y_cierra_transaccion() {
    let script = generate_dml_script(
        &users_plan(),
        &[],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("script vacío");
    assert!(script.is_empty());
    assert_eq!(script.statements, 0);
    assert_eq!(script.sql, "BEGIN;\nCOMMIT;\n");
}

#[test]
fn dml_incluye_cabecera_de_columnas_excluidas() {
    let mut plan = users_plan();
    plan.excluded_left = vec!["solo_izquierda".to_string()];
    plan.excluded_right = vec!["solo_derecha".to_string()];
    let script = generate_dml_script(&plan, &[], DbEngine::Postgres, &SyncOptions::default())
        .expect("cabecera de columnas excluidas");
    assert!(script
        .sql
        .contains("-- Columnas excluidas (solo izquierda): solo_izquierda"));
    assert!(script
        .sql
        .contains("-- Columnas excluidas (solo derecha): solo_derecha"));
}

#[test]
fn comentario_de_blob_sanitiza_saltos_de_linea_en_la_clave() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "files".to_string(),
        right_table: "files".to_string(),
        columns: vec![
            DiffColumn {
                name: "code".to_string(),
                left_type: CanonicalType::Text,
                right_type: CanonicalType::Text,
            },
            DiffColumn {
                name: "payload".to_string(),
                left_type: CanonicalType::Blob,
                right_type: CanonicalType::Blob,
            },
        ],
        key: vec![KeyColumn {
            name: "code".to_string(),
            left_type: CanonicalType::Text,
            right_type: CanonicalType::Text,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        vec![CanonicalValue::Text("a\nb".into())],
        vec![
            CanonicalValue::Text("a\nb".into()),
            CanonicalValue::LargeBlob {
                byte_len: 100_000,
                hash: [1; 32],
            },
        ],
    );

    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::Sqlite,
        &SyncOptions::default(),
    )
    .expect("comentario con salto de línea");
    let comment = script
        .sql
        .lines()
        .find(|line| line.starts_with("-- OMITIDO"))
        .expect("comentario de omisión");
    assert!(comment.contains(r#"pk="a\nb""#));
}

#[test]
fn dml_fuerza_collation_binaria_en_claves_de_texto() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "users".to_string(),
        right_table: "users".to_string(),
        columns: vec![
            DiffColumn {
                name: "code".to_string(),
                left_type: CanonicalType::Text,
                right_type: CanonicalType::Text,
            },
            DiffColumn {
                name: "name".to_string(),
                left_type: CanonicalType::Text,
                right_type: CanonicalType::Text,
            },
        ],
        key: vec![KeyColumn {
            name: "code".to_string(),
            left_type: CanonicalType::Text,
            right_type: CanonicalType::Text,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        vec![CanonicalValue::Text("Abc".into())],
        vec![
            CanonicalValue::Text("Abc".into()),
            CanonicalValue::Text("nombre".into()),
        ],
    );

    let postgres = generate_dml_script(
        &plan,
        &[RowDiff::RightOnly(row.clone())],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("clave de texto PostgreSQL");
    assert!(postgres
        .sql
        .contains(r#"WHERE "code" COLLATE "C" = 'Abc';"#));

    let mysql = generate_dml_script(
        &plan,
        &[RowDiff::RightOnly(row.clone())],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("clave de texto MySQL");
    assert!(mysql.sql.contains("WHERE BINARY `code` = 'Abc';"));

    let sqlite = generate_dml_script(
        &plan,
        &[RowDiff::RightOnly(row)],
        DbEngine::Sqlite,
        &SyncOptions::default(),
    )
    .expect("clave de texto SQLite");
    assert!(sqlite
        .sql
        .contains(r#"WHERE "code" COLLATE BINARY = 'Abc';"#));
}

#[tokio::test]
async fn dml_sqlite_generado_inserta_actualiza_y_elimina() {
    use sqlx::sqlite::SqlitePoolOptions;

    let target = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("SQLite destino");
    sqlx::raw_sql(
        "CREATE TABLE users (\
            id INTEGER PRIMARY KEY, \
            name TEXT, \
            active INTEGER, \
            created TEXT\
        ); \
        INSERT INTO users VALUES \
            (2, 'borrar', 0, '2020-01-01 00:00:00'), \
            (3, 'viejo', 1, '2020-01-01 00:00:00');",
    )
    .execute(&target)
    .await
    .expect("datos iniciales");

    let diffs = vec![
        RowDiff::LeftOnly(users_row(1, "nuevo", true, ts())),
        RowDiff::RightOnly(users_row(2, "borrar", false, ts())),
        RowDiff::Modified {
            pk: vec![CanonicalValue::Int(3)].into_boxed_slice(),
            left: users_row(3, "actualizado", true, ts()),
            right: users_row(3, "viejo", true, ts()),
            diff_cols: vec![1],
        },
    ];
    let script = generate_dml_script(
        &users_plan(),
        &diffs,
        DbEngine::Sqlite,
        &SyncOptions::default(),
    )
    .expect("DML SQLite");
    sqlx::raw_sql(sqlx::AssertSqlSafe(script.sql.clone()))
        .execute(&target)
        .await
        .expect("ejecutar DML generado");

    let rows = sqlx::query_as::<_, (i64, String)>("SELECT id, name FROM users ORDER BY id")
        .fetch_all(&target)
        .await
        .expect("consultar resultado");
    assert_eq!(
        rows,
        vec![(1, "nuevo".to_string()), (3, "actualizado".to_string())]
    );
}

#[test]
fn el_sink_de_archivo_produce_el_mismo_texto_que_el_buffer() {
    use crate::db::diff::sync_gen::{DmlScriptBuilder, FileSink, ScriptSink};

    let plan = users_plan();
    let diffs = vec![
        RowDiff::LeftOnly(users_row(1, "nuevo", true, ts())),
        RowDiff::RightOnly(users_row(2, "borrar", false, ts())),
        RowDiff::Modified {
            pk: vec![CanonicalValue::Int(3)].into_boxed_slice(),
            left: users_row(3, "después", true, ts()),
            right: users_row(3, "antes", true, ts()),
            diff_cols: vec![1],
        },
    ];
    let expected = generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
        .expect("script en memoria");

    let mut out = Vec::new();
    let mut sink = FileSink::new(&mut out);
    sink.begin().expect("BEGIN");
    {
        let mut builder = DmlScriptBuilder::new(
            &plan,
            DbEngine::Postgres,
            &SyncOptions::default(),
            &mut sink,
        );
        builder.write_header().expect("cabecera");
        for diff in &diffs {
            builder.push(diff).expect("diferencia");
        }
        builder.finish().expect("fin");
    }
    sink.finish().expect("COMMIT");
    let statements = sink.statement_count();
    let warnings = sink.warnings().to_vec();
    let out = sink.into_inner();

    assert_eq!(
        String::from_utf8(out.to_vec()).expect("UTF-8"),
        expected.sql
    );
    assert_eq!(statements, expected.statements);
    assert_eq!(warnings, expected.warnings);
}

#[test]
fn literales_no_alteran_nul_ni_caracteres_de_control() {
    let plan = users_plan();

    // PostgreSQL no puede representar NUL en texto: debe fallar, no borrarlo.
    let with_nul = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::Text("a\0b".into()),
            CanonicalValue::Bool(true),
            CanonicalValue::TimestampMicros(ts()),
        ],
    );
    let error = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(with_nul)],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect_err("NUL en PostgreSQL");
    assert!(error.to_string().contains("NUL"));

    // MySQL emite el texto como binario UTF-8: funciona con cualquier
    // sql_mode, incluido NO_BACKSLASH_ESCAPES.
    let with_controls = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::Text("a\\b\nc\0d".into()),
            CanonicalValue::Bool(true),
            CanonicalValue::TimestampMicros(ts()),
        ],
    );
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(with_controls)],
        DbEngine::MySql,
        &SyncOptions::default(),
    )
    .expect("texto MySQL con controles");
    // 61 5c 62 0a 63 00 64
    assert!(script
        .sql
        .contains("CONVERT(X'615c620a630064' USING utf8mb4)"));
}

#[test]
fn timestamp_naive_y_con_zona_se_distinguen() {
    let plan = DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "events".to_string(),
        right_table: "events".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "naive".to_string(),
                left_type: CanonicalType::Timestamp,
                right_type: CanonicalType::Timestamp,
            },
            DiffColumn {
                name: "zoned".to_string(),
                left_type: CanonicalType::TimestampUtc,
                right_type: CanonicalType::TimestampUtc,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    };
    let row = row(
        vec![CanonicalValue::Int(1)],
        vec![
            CanonicalValue::Int(1),
            CanonicalValue::TimestampMicros(ts()),
            CanonicalValue::TimestampMicros(ts()),
        ],
    );
    let script = generate_dml_script(
        &plan,
        &[RowDiff::LeftOnly(row)],
        DbEngine::Postgres,
        &SyncOptions::default(),
    )
    .expect("timestamps");
    assert!(script.sql.contains("'2024-01-02 03:04:05.123456'"));
    assert!(script.sql.contains("'2024-01-02 03:04:05.123456+00:00'"));
}
