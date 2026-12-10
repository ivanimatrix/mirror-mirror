//! Comparación de bases de datos y generación del parche SQL para el CLI.

use std::collections::BTreeSet;
use std::fs;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::cli::DbDiffArgs;
use crate::db::diff::{
    build_plan, data_diff_channel, diff_schemas, generate_ddl_script, run_data_diff, ChecksumStats,
    DataDiffEvent, DataDiffOptions, DataDiffPlan, DataSide, DmlScriptBuilder, FileSink, ScriptSink,
    SyncDirection, SyncOptions,
};
use crate::db::introspect::DbIntrospector;
use crate::db::profile::{self, DbProfile};
use crate::db::{DbEngine, DbError, SchemaIntrospector, SchemaMeta, TableKind};

const DEFAULT_WORKERS: usize = 2;

/// Resultado de una comparación de bases de datos.
#[derive(Debug, Serialize)]
pub struct DbReport {
    pub left: String,
    pub right: String,
    pub left_schema: String,
    pub right_schema: String,
    pub schema_only: bool,
    pub schema_equal: bool,
    pub schema_changes: Vec<String>,
    pub tables: Vec<TableReport>,
    pub warnings: Vec<String>,
    pub sql_statements: usize,
    pub has_differences: bool,
}

/// Resumen de datos de una tabla.
#[derive(Debug, Serialize)]
pub struct TableReport {
    pub table: String,
    pub mode: &'static str,
    pub identical: bool,
    pub identical_rows: u64,
    pub left_only: u64,
    pub right_only: u64,
    pub modified: u64,
    pub total_left: u64,
    pub total_right: u64,
    pub checksum_equal: Option<bool>,
}

struct DbOutcome {
    report: DbReport,
    script_path: PathBuf,
}

/// Ejecuta el subcomando `db-diff`.
pub fn run(args: DbDiffArgs) -> Result<bool, String> {
    let left_profile = resolve_profile(&args.left)?;
    let right_profile = resolve_profile(&args.right)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(DEFAULT_WORKERS)
        .thread_name("mirror-mirror-cli-db")
        .enable_all()
        .build()
        .map_err(|error| format!("no se pudo iniciar el runtime asíncrono: {error}"))?;

    let outcome = runtime
        .block_on(diff_async(&args, left_profile, right_profile))
        .map_err(|error| error.to_string())?;

    print_report(&outcome.report);

    if let Some(path) = &args.export_sql {
        write_script(path, &outcome.script_path)?;
        println!("Parche SQL escrito en {}", path.display());
    }
    let _ = fs::remove_file(&outcome.script_path);

    Ok(outcome.report.has_differences)
}

fn print_report(report: &DbReport) {
    println!(
        "Izquierda: {} (esquema «{}»)",
        report.left, report.left_schema
    );
    println!(
        "Derecha:   {} (esquema «{}»)",
        report.right, report.right_schema
    );
    println!();

    if report.schema_equal {
        println!("Esquema: sin diferencias.");
    } else {
        println!("Esquema: {} cambio(s).", report.schema_changes.len());
        for change in &report.schema_changes {
            println!("  {change}");
        }
    }

    if report.schema_only {
        println!("Datos: omitidos (--schema-only).");
    } else if report.tables.is_empty() {
        println!("Datos: no hay tablas comunes que comparar.");
    } else {
        println!("Datos:");
        for table in &report.tables {
            if table.identical {
                println!(
                    "  {:<32} igual ({} fila(s))",
                    table.table, table.identical_rows
                );
            } else if let Some(equal) = table.checksum_equal {
                println!(
                    "  {:<32} checksum distinto (izquierda {}, derecha {})",
                    table.table, table.total_left, table.total_right
                );
                if !equal {
                    println!("      no hay clave única: no se puede generar DML por fila");
                }
            } else {
                println!(
                    "  {:<32} +{} -{} ~{} ({} fila(s) iguales)",
                    table.table,
                    table.left_only,
                    table.right_only,
                    table.modified,
                    table.identical_rows
                );
            }
        }
    }

    if !report.warnings.is_empty() {
        eprintln!("\nAdvertencias:");
        for warning in &report.warnings {
            eprintln!("  {warning}");
        }
    }

    println!();
    if report.has_differences {
        println!(
            "Resultado: hay diferencias ({} sentencia(s) SQL).",
            report.sql_statements
        );
    } else {
        println!("Resultado: sin diferencias.");
    }
}

fn write_script(path: &Path, source: &Path) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|error| format!("no se pudo crear «{}»: {error}", parent.display()))?;
    }
    let mut input = File::open(source)
        .map_err(|error| format!("no se pudo abrir «{}»: {error}", source.display()))?;
    crate::fsio::write_atomic_with(path, false, |output| {
        std::io::copy(&mut input, output).map(|_| ())
    })
    .map_err(|error| format!("no se pudo escribir «{}»: {error}", path.display()))
}

fn io_error(context: &str, error: std::io::Error) -> DbError {
    DbError::SyncGen(format!("{context}: {error}"))
}

async fn diff_async(
    args: &DbDiffArgs,
    left_profile: DbProfile,
    right_profile: DbProfile,
) -> Result<DbOutcome, DbError> {
    let cancel = CancellationToken::new();
    // Ctrl-C en la terminal cancela introspección y comparación en curso.
    {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                cancel.cancel();
            }
        });
    }
    let left = DbIntrospector::connect(&left_profile, &cancel).await?;
    let right = DbIntrospector::connect(&right_profile, &cancel).await?;

    let (left_schemas, right_schemas) =
        tokio::try_join!(left.list_schemas(), right.list_schemas())?;
    let requested = args.schema.as_deref().unwrap_or_default();
    let left_schema = pick_schema(&left_profile, &left_schemas, requested)?;
    let right_schema = pick_schema(&right_profile, &right_schemas, requested)?;

    let (left_meta, right_meta) = tokio::try_join!(
        left.introspect_schema(&left_schema, &cancel),
        right.introspect_schema(&right_schema, &cancel)
    )?;

    let schema_diff = diff_schemas(&left_meta, &right_meta);
    let schema_changes = schema_diff
        .changes
        .iter()
        .map(describe_change)
        .collect::<Vec<_>>();
    let schema_equal = schema_changes.is_empty();

    let options = SyncOptions {
        direction: SyncDirection::LeftToRight,
        ..SyncOptions::default()
    };
    let mut warnings = Vec::new();
    let ddl = generate_ddl_script(&left_meta, &right_meta, &options)?;
    warnings.extend(ddl.warnings.iter().cloned());

    let script_path = temp_script_path();
    let file = File::create(&script_path)
        .map_err(|error| io_error("no se pudo crear el script temporal", error))?;
    let mut out = BufWriter::new(file);
    let mut statements = ddl.statements;
    writeln!(out, "-- Generado por mirror-mirror db-diff")
        .map_err(|error| io_error("no se pudo escribir el script", error))?;
    writeln!(
        out,
        "-- Izquierda: {}",
        sql_comment(&format!("{} (esquema {})", left_profile.name, left_schema))
    )
    .map_err(|error| io_error("no se pudo escribir el script", error))?;
    writeln!(
        out,
        "-- Derecha:   {}",
        sql_comment(&format!(
            "{} (esquema {})",
            right_profile.name, right_schema
        ))
    )
    .map_err(|error| io_error("no se pudo escribir el script", error))?;
    writeln!(out, "-- Sentido: {}\n", options.direction.label())
        .map_err(|error| io_error("no se pudo escribir el script", error))?;
    out.write_all(ddl.sql.as_bytes())
        .map_err(|error| io_error("no se pudo escribir el script", error))?;

    let mut tables = Vec::new();
    let mut data_differences = false;

    if !args.schema_only {
        let left_side = left.data_side()?;
        let right_side = right.data_side()?;
        let common = common_tables(&left_meta, &right_meta);
        for table in common {
            let (Some(left_table), Some(right_table)) =
                (left_meta.tables.get(&table), right_meta.tables.get(&table))
            else {
                continue;
            };
            let plan = match build_plan(
                &left_schema,
                left_table,
                &right_schema,
                right_table,
                DataDiffOptions::default(),
            ) {
                Ok(plan) => plan,
                Err(error) => {
                    warnings.push(format!("{table}: {error}"));
                    continue;
                }
            };
            let target_engine = right_meta.engine;
            let result = run_table_diff(
                &plan,
                left_side.clone(),
                right_side.clone(),
                target_engine,
                &options,
                &cancel,
            )
            .await?;
            if result.table.identical {
                // El DML vacío no aporta nada al parche.
                if let Some(path) = &result.dml_path {
                    let _ = fs::remove_file(path);
                }
            } else {
                data_differences = true;
                if plan.mode != crate::db::diff::DiffMode::Merge {
                    warnings.push(format!(
                        "{table}: sin clave única; comparación {}; se omite el DML por fila",
                        match plan.mode {
                            crate::db::diff::DiffMode::Exact => "exacta (multiconjunto)",
                            crate::db::diff::DiffMode::Checksum => "checksum (probabilística)",
                            crate::db::diff::DiffMode::Merge => "merge",
                        }
                    ));
                }
                if let Some(path) = &result.dml_path {
                    let mut dml = File::open(path)
                        .map_err(|error| io_error("no se pudo abrir el DML temporal", error))?;
                    writeln!(out)
                        .map_err(|error| io_error("no se pudo escribir el script", error))?;
                    std::io::copy(&mut dml, &mut out)
                        .map_err(|error| io_error("no se pudo copiar el DML", error))?;
                    let _ = fs::remove_file(path);
                    statements += result.statements;
                }
            }
            warnings.extend(result.warnings);
            tables.push(result.table);
        }
    }

    let has_differences = !schema_equal || data_differences;
    if !has_differences {
        out.write_all(b"-- Sin diferencias.\n")
            .map_err(|error| io_error("no se pudo escribir el script", error))?;
    }
    out.flush()
        .map_err(|error| io_error("no se pudo vaciar el script", error))?;
    out.get_ref()
        .sync_all()
        .map_err(|error| io_error("no se pudo sincronizar el script", error))?;

    Ok(DbOutcome {
        report: DbReport {
            left: left_profile.name.clone(),
            right: right_profile.name.clone(),
            left_schema,
            right_schema,
            schema_only: args.schema_only,
            schema_equal,
            schema_changes,
            tables,
            warnings: dedupe(warnings),
            sql_statements: statements,
            has_differences,
        },
        script_path,
    })
}

fn temp_script_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "mirror-mirror-cli-db-{}-{}.sql",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ))
}

struct TableRun {
    table: TableReport,
    dml_path: Option<PathBuf>,
    statements: usize,
    warnings: Vec<String>,
}

async fn run_table_diff(
    plan: &DataDiffPlan,
    left: DataSide,
    right: DataSide,
    target_engine: DbEngine,
    options: &SyncOptions,
    cancel: &CancellationToken,
) -> Result<TableRun, DbError> {
    let (tx, mut rx) = data_diff_channel(&plan.options);
    let runner_plan = plan.clone();
    let runner_cancel = cancel.clone();
    let handle =
        tokio::spawn(
            async move { run_data_diff(left, right, runner_plan, &runner_cancel, tx).await },
        );

    // El DML de cada tabla se escribe en su propio temporal: si la tabla no
    // tiene diferencias se descarta sin añadir nada al parche. Las tablas sin
    // clave única no admiten DML por fila (no hay WHERE seguro).
    let (dml_path, warnings, dml_statements, checksum) =
        if plan.mode == crate::db::diff::DiffMode::Merge {
            let path = temp_script_path();
            let file = File::create(&path)
                .map_err(|error| io_error("no se pudo crear el DML temporal", error))?;
            let mut sink = FileSink::new(BufWriter::new(file));
            sink.begin()?;
            let mut checksum: Option<ChecksumStats> = None;
            {
                let mut builder = DmlScriptBuilder::new(plan, target_engine, options, &mut sink);
                builder.write_header()?;
                while let Some(event) = rx.recv().await {
                    match event {
                        DataDiffEvent::Chunk(diffs) => {
                            for diff in &diffs {
                                if let Err(error) = builder.push(diff) {
                                    handle.abort();
                                    let _ = fs::remove_file(&path);
                                    return Err(error);
                                }
                            }
                        }
                        DataDiffEvent::Checksum(stats) => checksum = Some(stats),
                        DataDiffEvent::Finished(_) => {}
                    }
                }
                builder.finish()?;
            }
            let warnings = sink.warnings().to_vec();
            let statements = sink.statement_count();
            sink.finish()?;
            let mut writer = sink.into_inner();
            writer
                .flush()
                .map_err(|error| io_error("no se pudo vaciar el DML temporal", error))?;
            let file = writer.into_inner().map_err(|error| {
                DbError::SyncGen(format!("no se pudo cerrar el DML temporal: {error}"))
            })?;
            file.sync_all()
                .map_err(|error| io_error("no se pudo sincronizar el DML temporal", error))?;
            drop(file);
            (Some(path), warnings, statements, checksum)
        } else {
            let mut checksum: Option<ChecksumStats> = None;
            while let Some(event) = rx.recv().await {
                if let DataDiffEvent::Checksum(stats) = event {
                    checksum = Some(stats);
                }
            }
            (None, Vec::new(), 0, checksum)
        };

    let stats = match handle.await {
        Ok(result) => result?,
        Err(error) => {
            if let Some(path) = &dml_path {
                let _ = fs::remove_file(path);
            }
            return Err(DbError::DataDiff(format!(
                "la tarea de comparación de «{}» falló: {error}",
                plan.left_table
            )));
        }
    };
    let checksum_equal = checksum.as_ref().map(|stats| stats.equal);
    let identical = match checksum {
        Some(stats) => stats.equal,
        None => stats.left_only == 0 && stats.right_only == 0 && stats.modified == 0,
    };
    Ok(TableRun {
        table: TableReport {
            table: plan.left_table.clone(),
            mode: match plan.mode {
                crate::db::diff::DiffMode::Merge => "merge",
                crate::db::diff::DiffMode::Checksum => "checksum",
                crate::db::diff::DiffMode::Exact => "exacto",
            },
            identical,
            identical_rows: stats.identical_rows,
            left_only: stats.left_only,
            right_only: stats.right_only,
            modified: stats.modified,
            total_left: stats.total_left,
            total_right: stats.total_right,
            checksum_equal,
        },
        dml_path,
        statements: dml_statements,
        warnings,
    })
}

fn common_tables(left: &SchemaMeta, right: &SchemaMeta) -> Vec<String> {
    let mut names = BTreeSet::new();
    for (name, table) in &left.tables {
        if table.kind != TableKind::Table {
            continue;
        }
        if right
            .tables
            .get(name)
            .is_some_and(|right_table| right_table.kind == TableKind::Table)
        {
            names.insert(name.clone());
        }
    }
    names.into_iter().collect()
}

fn describe_change(change: &crate::db::TableChange) -> String {
    match change {
        crate::db::TableChange::OnlyLeft { table, .. } => format!("solo izquierda: {table}"),
        crate::db::TableChange::OnlyRight { table, .. } => format!("solo derecha: {table}"),
        crate::db::TableChange::Modified { table, .. } => format!("modificada: {table}"),
    }
}

fn pick_schema(
    profile: &DbProfile,
    schemas: &[String],
    requested: &str,
) -> Result<String, DbError> {
    let requested = requested.trim();
    if !requested.is_empty() {
        if schemas.iter().any(|schema| schema == requested) {
            return Ok(requested.to_string());
        }
        return Err(DbError::Connection(format!(
            "el esquema «{requested}» no existe o no es visible en «{}»",
            profile.name
        )));
    }
    let preferred = match profile.engine {
        DbEngine::Postgres => "public",
        DbEngine::MySql => profile.database.as_str(),
        DbEngine::Sqlite => "main",
    };
    if !preferred.is_empty() && schemas.iter().any(|schema| schema == preferred) {
        return Ok(preferred.to_string());
    }
    schemas.first().cloned().ok_or_else(|| {
        DbError::Connection(format!(
            "«{}» no expone ningún esquema visible",
            profile.name
        ))
    })
}

fn dedupe(mut values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values.retain(|value| seen.insert(value.clone()));
    values
}

fn sql_comment(text: &str) -> String {
    text.replace(['\n', '\r'], " ").replace('\0', " ")
}

/// Resuelve un perfil guardado (por nombre o id) o una URI de conexión.
pub fn resolve_profile(spec: &str) -> Result<DbProfile, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("el perfil o la URI de conexión está vacío".to_string());
    }

    let profiles = profile::load_profiles();
    if let Some(found) = profiles
        .iter()
        .find(|candidate| candidate.id == spec || candidate.name == spec)
    {
        return Ok(found.clone());
    }
    if let Some(found) = profiles
        .iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(spec))
    {
        return Ok(found.clone());
    }

    if let Some(profile) = profile_from_uri(spec)? {
        return Ok(profile);
    }

    Err(format!(
        "no se encontró el perfil «{spec}»; indica un nombre guardado o una URI \
(sqlite://, postgres:// o mysql://)"
    ))
}

fn profile_from_uri(uri: &str) -> Result<Option<DbProfile>, String> {
    let lower = uri.to_ascii_lowercase();
    if lower.starts_with("sqlite:") {
        return Ok(Some(sqlite_profile(uri)?));
    }
    if lower.starts_with("postgres://")
        || lower.starts_with("postgresql://")
        || lower.starts_with("mysql://")
    {
        return Ok(Some(network_profile(uri)?));
    }
    if Path::new(uri).is_file() {
        return Ok(Some(sqlite_profile(&format!("sqlite://{uri}"))?));
    }
    Ok(None)
}

fn sqlite_profile(uri: &str) -> Result<DbProfile, String> {
    let lower = uri.to_ascii_lowercase();
    let rest = if lower.starts_with("sqlite://") {
        &uri["sqlite://".len()..]
    } else if lower.starts_with("sqlite:") {
        &uri["sqlite:".len()..]
    } else {
        uri
    };
    let path = match rest.split_once('?') {
        Some((path, _query)) => path,
        None => rest,
    };
    if path.trim().is_empty() || path == ":memory:" {
        return Err("la URI SQLite debe apuntar a un archivo existente".to_string());
    }
    let mut profile = DbProfile::new(
        format!("cli-sqlite-{}", blake3::hash(path.as_bytes()).to_hex()),
        format!("SQLite {path}"),
        DbEngine::Sqlite,
    );
    profile.path = Some(path.to_string());
    Ok(profile)
}

fn network_profile(uri: &str) -> Result<DbProfile, String> {
    let parsed = Url::parse(uri).map_err(|error| format!("URI de conexión inválida: {error}"))?;
    let engine = match parsed.scheme() {
        "postgres" | "postgresql" => DbEngine::Postgres,
        "mysql" => DbEngine::MySql,
        other => return Err(format!("esquema de URI no soportado: {other}")),
    };
    let host = parsed.host_str().unwrap_or_default().to_string();
    if host.is_empty() {
        return Err("la URI no incluye un host".to_string());
    }
    let database = parsed.path().trim_start_matches('/').to_string();
    let mut profile = DbProfile::new(
        format!(
            "cli-uri-{}",
            blake3::hash(uri.split('@').next_back().unwrap_or(uri).as_bytes()).to_hex()
        ),
        format!("{} {host}/{database}", engine.name()),
        engine,
    );
    profile.host = host;
    profile.port = parsed.port().unwrap_or(profile.port);
    profile.user = decode_component(parsed.username());
    profile.password = parsed.password().map(decode_component);
    profile.database = database;

    for (key, value) in parsed.query_pairs() {
        let key = key.into_owned();
        let value = value.into_owned();
        let key_lower = key.to_ascii_lowercase();
        if key_lower == "password" || key_lower.contains("secret") {
            continue;
        }
        match key_lower.as_str() {
            "sslmode" | "ssl-mode" | "ssl_mode" => profile.ssl_mode = Some(value),
            "dbname" | "database" if profile.database.is_empty() => profile.database = value,
            "connect_timeout" | "connect_timeout_secs" => {
                if let Ok(seconds) = value.parse::<u64>() {
                    profile.connect_timeout_secs = seconds.clamp(1, 300);
                }
            }
            _ => {
                profile.params.insert(key, value);
            }
        }
    }
    Ok(profile)
}

fn decode_component(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::{resolve_profile, sql_comment, DbEngine};

    #[test]
    fn resuelve_uri_sqlite() {
        let profile = resolve_profile("sqlite:///tmp/ejemplo.db").expect("URI SQLite");
        assert_eq!(profile.engine, DbEngine::Sqlite);
        assert_eq!(profile.path.as_deref(), Some("/tmp/ejemplo.db"));
    }

    #[test]
    fn resuelve_uri_postgres_y_decodifica_credenciales() {
        let profile =
            resolve_profile("postgres://us%65r:cl%40ve@db.local:5433/ventas?sslmode=require")
                .expect("URI PostgreSQL");
        assert_eq!(profile.engine, DbEngine::Postgres);
        assert_eq!(profile.host, "db.local");
        assert_eq!(profile.port, 5433);
        assert_eq!(profile.user, "user");
        assert_eq!(profile.password.as_deref(), Some("cl@ve"));
        assert_eq!(profile.database, "ventas");
        assert_eq!(profile.ssl_mode.as_deref(), Some("require"));
    }

    #[test]
    fn rechaza_una_ruta_inexistente() {
        let error = resolve_profile("ruta/que-no-existe.db").expect_err("debe fallar");
        assert!(error.contains("no se encontró"));
    }

    #[test]
    fn los_comentarios_sql_no_admiten_saltos_de_linea() {
        assert_eq!(sql_comment("uno\ndos"), "uno dos");
    }
}
