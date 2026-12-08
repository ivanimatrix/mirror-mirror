//! Pruebas de integración del modo CLI sin servidor gráfico.
//!
//! Ejecutan el binario real (`CARGO_BIN_EXE_mirror-mirror`) con `DISPLAY`
//! eliminado para garantizar que `diff` y `db-diff` no inicializan `eframe`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mirror-mirror"))
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("ejecutar mirror-mirror")
}

async fn create_db(path: &Path, rows: &[(i64, &str)]) -> SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .expect("abrir SQLite temporal");
    let ddl = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
               CREATE INDEX users_name ON users(name);";
    sqlx::raw_sql(sqlx::AssertSqlSafe(ddl.to_owned()))
        .execute(&pool)
        .await
        .expect("crear esquema de prueba");
    for (id, name) in rows {
        let sql = format!("INSERT INTO users (id, name) VALUES ({id}, '{name}');");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&pool)
            .await
            .expect("insertar fila de prueba");
    }
    pool
}

#[test]
fn diff_de_archivos_funciona_sin_display_y_devuelve_1_con_diferencias() {
    let root = tempfile::tempdir().expect("carpeta temporal");
    let left = root.path().join("izq");
    let right = root.path().join("der");
    fs::create_dir_all(&left).expect("crear izquierda");
    fs::create_dir_all(&right).expect("crear derecha");
    fs::write(left.join("igual.txt"), "mismo\n").expect("escribir izquierda");
    fs::write(right.join("igual.txt"), "mismo\n").expect("escribir derecha");
    fs::write(left.join("cambio.txt"), "uno\n").expect("escribir izquierda");
    fs::write(right.join("cambio.txt"), "dos\n").expect("escribir derecha");

    let output = run_cli(&[
        "diff",
        left.to_str().expect("ruta UTF-8"),
        right.to_str().expect("ruta UTF-8"),
        "--format",
        "json",
    ]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("informe JSON válido");
    assert_eq!(report["identical"], serde_json::Value::Bool(false));
    assert_eq!(report["summary"]["different"], serde_json::Value::from(1));
}

#[test]
fn diff_semantico_ignora_el_orden_de_claves_json() {
    let root = tempfile::tempdir().expect("carpeta temporal");
    let left = root.path().join("izq");
    let right = root.path().join("der");
    fs::create_dir_all(&left).expect("crear izquierda");
    fs::create_dir_all(&right).expect("crear derecha");
    fs::write(left.join("datos.json"), "{\"b\":2,\"a\":1}\n").expect("escribir JSON");
    fs::write(right.join("datos.json"), "{\n  \"a\": 1,\n  \"b\": 2\n}\n").expect("escribir JSON");

    let raw = run_cli(&[
        "diff",
        left.to_str().expect("ruta UTF-8"),
        right.to_str().expect("ruta UTF-8"),
        "--format",
        "json",
    ]);
    assert_eq!(
        raw.status.code(),
        Some(1),
        "el orden de claves debe diferir en modo crudo"
    );

    let semantic = run_cli(&[
        "diff",
        left.to_str().expect("ruta UTF-8"),
        right.to_str().expect("ruta UTF-8"),
        "--semantic",
    ]);
    assert_eq!(
        semantic.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&semantic.stdout),
        String::from_utf8_lossy(&semantic.stderr)
    );
}

#[tokio::test]
async fn db_diff_sin_display_genera_y_aplica_un_parche_sql_valido() {
    let root = tempfile::tempdir().expect("carpeta temporal");
    let left_path = root.path().join("izquierda.sqlite");
    let right_path = root.path().join("derecha.sqlite");
    let patch_path = root.path().join("patch.sql");

    let left = create_db(&left_path, &[(1, "ana"), (2, "luis")]).await;
    let right = create_db(&right_path, &[(1, "ana"), (3, "pepe")]).await;

    let left_uri = format!("sqlite://{}", left_path.display());
    let right_uri = format!("sqlite://{}", right_path.display());
    let output = run_cli(&[
        "db-diff",
        "--left",
        &left_uri,
        "--right",
        &right_uri,
        "--export-sql",
        patch_path.to_str().expect("ruta UTF-8"),
    ]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let patch = fs::read_to_string(&patch_path).expect("leer parche SQL");
    assert!(patch.contains("BEGIN;"), "parche sin transacción: {patch}");
    assert!(patch.contains("COMMIT;"), "parche sin commit: {patch}");
    assert!(patch.contains("INSERT INTO"), "falta el INSERT: {patch}");
    assert!(patch.contains("DELETE FROM"), "falta el DELETE: {patch}");

    sqlx::raw_sql(sqlx::AssertSqlSafe(patch))
        .execute(&right)
        .await
        .expect("aplicar el parche sobre la base derecha");
    let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM users ORDER BY id")
        .fetch_all(&right)
        .await
        .expect("leer filas después del parche");
    assert_eq!(rows, vec![(1, "ana".into()), (2, "luis".into())]);

    left.close().await;
    right.close().await;
}

#[tokio::test]
async fn db_diff_schema_only_no_genera_dml_de_datos() {
    let root = tempfile::tempdir().expect("carpeta temporal");
    let left_path = root.path().join("izquierda.sqlite");
    let right_path = root.path().join("derecha.sqlite");
    let patch_path = root.path().join("patch.sql");

    let left = create_db(&left_path, &[(1, "ana"), (2, "luis")]).await;
    let right = create_db(&right_path, &[(1, "ana"), (3, "pepe")]).await;

    let output = run_cli(&[
        "db-diff",
        "--left",
        &format!("sqlite://{}", left_path.display()),
        "--right",
        &format!("sqlite://{}", right_path.display()),
        "--schema-only",
        "--export-sql",
        patch_path.to_str().expect("ruta UTF-8"),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let patch = fs::read_to_string(&patch_path).expect("leer parche SQL");
    assert!(
        !patch.contains("INSERT INTO"),
        "schema-only no debe incluir DML"
    );
    assert!(
        !patch.contains("DELETE FROM"),
        "schema-only no debe incluir DML"
    );

    left.close().await;
    right.close().await;
}
