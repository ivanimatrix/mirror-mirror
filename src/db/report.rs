//! Informes de comparación de datos en HTML, CSV y JSON.
//!
//! Las diferencias se leen por lotes desde el almacén temporal de la sesión:
//! nunca se cargan todas las filas en memoria. El archivo se escribe de forma
//! atómica mediante [`crate::fsio::write_atomic_with`].

use std::io::{self, Write};
use std::path::Path;

use tokio::runtime::Handle;

use crate::db::diff::{ChecksumStats, DataDiffPlan, DiffMode, DiffStats, DiffStore, RowDiff};
use crate::db::model::CanonicalValue;

/// Formato del informe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReportFormat {
    #[default]
    Html,
    Csv,
    Json,
}

impl ReportFormat {
    pub fn label(self) -> &'static str {
        match self {
            ReportFormat::Html => "HTML",
            ReportFormat::Csv => "CSV",
            ReportFormat::Json => "JSON",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ReportFormat::Html => "html",
            ReportFormat::Csv => "csv",
            ReportFormat::Json => "json",
        }
    }

    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "csv" => ReportFormat::Csv,
            "json" => ReportFormat::Json,
            _ => ReportFormat::Html,
        }
    }
}

/// Resumen de una tabla en el informe.
#[derive(Debug, Clone)]
pub struct ReportTable {
    pub name: String,
    pub status: String,
    pub columns: usize,
}

/// Metadatos y opciones incluidos en el informe.
#[derive(Debug, Clone)]
pub struct ReportContext {
    pub generated_at: String,
    pub left: String,
    pub right: String,
    pub direction: String,
    pub left_schema: String,
    pub right_schema: String,
    pub table: String,
    pub tables: Vec<ReportTable>,
    pub stats: DiffStats,
    pub checksum: Option<ChecksumStats>,
    pub warnings: Vec<String>,
    pub blob_mode: String,
    pub keyless_mode: String,
    pub trim_trailing_spaces: bool,
    pub excluded_columns: Vec<String>,
}

/// Resultado de escribir un informe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportOutcome {
    pub rows: usize,
}

/// Escribe el informe en `path` leyendo las diferencias por lotes.
pub fn write_report(
    format: ReportFormat,
    path: &Path,
    context: &ReportContext,
    plan: &DataDiffPlan,
    store: &DiffStore,
    handle: &Handle,
) -> Result<ReportOutcome, String> {
    let mut rows = 0usize;
    crate::fsio::write_atomic_with(path, false, |file| {
        rows = match format {
            ReportFormat::Csv => write_csv(file, context, plan, store, handle),
            ReportFormat::Json => write_json(file, context, plan, store, handle),
            ReportFormat::Html => write_html(file, context, plan, store, handle),
        }
        .map_err(io::Error::other)?;
        Ok(())
    })?;
    Ok(ReportOutcome { rows })
}

fn each_row(
    store: &DiffStore,
    handle: &Handle,
    mut visit: impl FnMut(&RowDiff) -> io::Result<()>,
) -> io::Result<usize> {
    let mut cursor = 0i64;
    let mut count = 0usize;
    loop {
        let batch = handle
            .block_on(store.batch_after(cursor, 1_000))
            .map_err(io::Error::other)?;
        if batch.is_empty() {
            break;
        }
        for (id, diff) in &batch {
            visit(diff)?;
            cursor = *id;
            count += 1;
        }
    }
    Ok(count)
}

fn write_csv(
    out: &mut dyn Write,
    context: &ReportContext,
    plan: &DataDiffPlan,
    store: &DiffStore,
    handle: &Handle,
) -> Result<usize, String> {
    writeln!(
        out,
        "estado,clave,{}",
        plan.columns
            .iter()
            .map(|column| csv_escape(&column.name))
            .collect::<Vec<_>>()
            .join(",")
    )
    .map_err(|error| error.to_string())?;
    let rows = each_row(store, handle, |diff| {
        let mut fields = vec![status_label(diff).to_string(), csv_escape(&key_text(diff))];
        for index in 0..plan.columns.len() {
            fields.push(csv_escape(&cell_text(diff, index)));
        }
        writeln!(out, "{}", fields.join(","))
    })
    .map_err(|error| error.to_string())?;

    // Resumen al final como comentario CSV, sin romper el formato tabular.
    writeln!(
        out,
        "# generado={} izquierda={} derecha={} tabla={} identicas={} izq={} der={} mod={}",
        context.generated_at,
        csv_escape(&context.left),
        csv_escape(&context.right),
        csv_escape(&context.table),
        context.stats.identical_rows,
        context.stats.left_only,
        context.stats.right_only,
        context.stats.modified
    )
    .map_err(|error| error.to_string())?;
    Ok(rows)
}

fn write_json(
    out: &mut dyn Write,
    context: &ReportContext,
    plan: &DataDiffPlan,
    store: &DiffStore,
    handle: &Handle,
) -> Result<usize, String> {
    let metadata = serde_json::json!({
        "generado": context.generated_at,
        "izquierda": context.left,
        "derecha": context.right,
        "direccion": context.direction,
        "esquema_izquierda": context.left_schema,
        "esquema_derecha": context.right_schema,
        "tabla": context.table,
        "tablas": context.tables.iter().map(|table| serde_json::json!({
            "nombre": table.name,
            "estado": table.status,
            "columnas": table.columns,
        })).collect::<Vec<_>>(),
        "estadisticas": {
            "modo": mode_label(context.stats.mode),
            "identicas": context.stats.identical_rows,
            "solo_izquierda": context.stats.left_only,
            "solo_derecha": context.stats.right_only,
            "modificadas": context.stats.modified,
            "filas_izquierda": context.stats.total_left,
            "filas_derecha": context.stats.total_right,
            "checksum": context.checksum.map(|checksum| serde_json::json!({
                "izquierda": checksum.left_count,
                "derecha": checksum.right_count,
                "iguales": checksum.equal,
            })),
        },
        "advertencias": context.warnings,
        "opciones": {
            "blob": context.blob_mode,
            "sin_clave": context.keyless_mode,
            "espacios_finales": context.trim_trailing_spaces,
            "columnas_excluidas": context.excluded_columns,
        },
        "columnas": plan.columns.iter().map(|column| column.name.clone()).collect::<Vec<_>>(),
    });
    out.write_all(b"{\"metadatos\":")
        .map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut *out, &metadata).map_err(|error| error.to_string())?;
    out.write_all(b",\n\"diferencias\":[")
        .map_err(|error| error.to_string())?;
    let mut first = true;
    let rows = each_row(store, handle, |diff| {
        if !first {
            out.write_all(b",\n").map_err(io::Error::other)?;
        }
        first = false;
        let left = row_values(diff, plan, true);
        let right = row_values(diff, plan, false);
        let row = serde_json::json!({
            "estado": status_label(diff),
            "clave": key_values(diff),
            "izquierda": left,
            "derecha": right,
            "columnas_diferentes": match diff {
                RowDiff::Modified { diff_cols, .. } => diff_cols.iter().filter_map(|index| {
                    plan.columns.get(usize::from(*index)).map(|column| column.name.clone())
                }).collect::<Vec<_>>(),
                _ => Vec::new(),
            },
        });
        serde_json::to_writer(&mut *out, &row).map_err(io::Error::other)
    })
    .map_err(|error| error.to_string())?;
    out.write_all(b"]}\n").map_err(|error| error.to_string())?;
    Ok(rows)
}

fn write_html(
    out: &mut dyn Write,
    context: &ReportContext,
    plan: &DataDiffPlan,
    store: &DiffStore,
    handle: &Handle,
) -> Result<usize, String> {
    writeln!(
        out,
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\">\
         <title>Informe de comparación de datos</title>\
         <style>body{{font-family:system-ui,sans-serif;margin:2rem;color:#222}}\
         table{{border-collapse:collapse;width:100%;font-size:12px}}\
         th,td{{border:1px solid #ddd;padding:4px 6px;vertical-align:top}}\
         th{{background:#f3f3f3;text-align:left}}\
         .mod{{background:#fff8e1}}.izq{{background:#fdecea}}.der{{background:#e8f5e9}}\
         .meta{{display:grid;grid-template-columns:max-content 1fr;gap:4px 14px;margin-bottom:1rem}}\
         .warn{{background:#fff4e5;border-left:4px solid #f0a000;padding:8px;margin:1rem 0}}\
         </style></head><body>"
    )
    .map_err(|error| error.to_string())?;
    writeln!(
        out,
        "<h1>Comparación de datos: {}</h1>",
        html_escape(&context.table)
    )
    .map_err(|error| error.to_string())?;
    writeln!(
        out,
        "<div class=\"meta\">\
         <strong>Generado</strong><span>{}</span>\
         <strong>Izquierda</strong><span>{} · esquema {}</span>\
         <strong>Derecha</strong><span>{} · esquema {}</span>\
         <strong>Dirección</strong><span>{}</span>\
         <strong>Modo</strong><span>{}</span>\
         <strong>Estadísticas</strong><span>idénticas {}, solo izquierda {}, solo derecha {}, modificadas {}</span>\
         <strong>Opciones</strong><span>BLOB {}, sin clave {}, espacios finales {}</span>\
         </div>",
        html_escape(&context.generated_at),
        html_escape(&context.left),
        html_escape(&context.left_schema),
        html_escape(&context.right),
        html_escape(&context.right_schema),
        html_escape(&context.direction),
        mode_label(context.stats.mode),
        context.stats.identical_rows,
        context.stats.left_only,
        context.stats.right_only,
        context.stats.modified,
        html_escape(&context.blob_mode),
        html_escape(&context.keyless_mode),
        context.trim_trailing_spaces
    )
    .map_err(|error| error.to_string())?;
    if !context.warnings.is_empty() {
        writeln!(out, "<div class=\"warn\"><strong>Advertencias</strong><ul>")
            .map_err(|error| error.to_string())?;
        for warning in &context.warnings {
            writeln!(out, "<li>{}</li>", html_escape(warning))
                .map_err(|error| error.to_string())?;
        }
        writeln!(out, "</ul></div>").map_err(|error| error.to_string())?;
    }
    if !context.tables.is_empty() {
        writeln!(
            out,
            "<h2>Tablas comparadas</h2><table><thead><tr><th>Tabla</th><th>Estado</th><th>Columnas</th></tr></thead><tbody>"
        )
        .map_err(|error| error.to_string())?;
        for table in &context.tables {
            writeln!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                html_escape(&table.name),
                html_escape(&table.status),
                table.columns
            )
            .map_err(|error| error.to_string())?;
        }
        writeln!(out, "</tbody></table>").map_err(|error| error.to_string())?;
    }
    writeln!(
        out,
        "<h2>Diferencias</h2><table><thead><tr><th>Estado</th><th>Clave</th>"
    )
    .map_err(|error| error.to_string())?;
    for column in &plan.columns {
        writeln!(out, "<th>{}</th>", html_escape(&column.name))
            .map_err(|error| error.to_string())?;
    }
    writeln!(out, "</tr></thead><tbody>").map_err(|error| error.to_string())?;
    let rows = each_row(store, handle, |diff| {
        let class = match diff {
            RowDiff::LeftOnly(_) => "izq",
            RowDiff::RightOnly(_) => "der",
            RowDiff::Modified { .. } => "mod",
        };
        write!(
            out,
            "<tr class=\"{class}\"><td>{}</td><td>{}</td>",
            html_escape(status_label(diff)),
            html_escape(&key_text(diff))
        )
        .map_err(io::Error::other)?;
        for index in 0..plan.columns.len() {
            write!(out, "<td>{}</td>", html_escape(&cell_text(diff, index)))
                .map_err(io::Error::other)?;
        }
        out.write_all(b"</tr>\n").map_err(io::Error::other)
    })
    .map_err(|error| error.to_string())?;
    writeln!(out, "</tbody></table></body></html>").map_err(|error| error.to_string())?;
    Ok(rows)
}

fn mode_label(mode: DiffMode) -> &'static str {
    match mode {
        DiffMode::Merge => "merge por clave única",
        DiffMode::Exact => "exacta (multiconjunto)",
        DiffMode::Checksum => "checksum (probabilística)",
    }
}

fn status_label(diff: &RowDiff) -> &'static str {
    match diff {
        RowDiff::LeftOnly(_) => "solo izquierda",
        RowDiff::RightOnly(_) => "solo derecha",
        RowDiff::Modified { .. } => "modificada",
    }
}

fn key_values(diff: &RowDiff) -> Vec<serde_json::Value> {
    diff.key().iter().map(value_json).collect()
}

fn key_text(diff: &RowDiff) -> String {
    diff.key()
        .iter()
        .map(value_text)
        .collect::<Vec<_>>()
        .join(", ")
}

fn row_values(
    diff: &RowDiff,
    plan: &DataDiffPlan,
    left: bool,
) -> serde_json::Map<String, serde_json::Value> {
    let row = match (diff, left) {
        (RowDiff::LeftOnly(row), true) | (RowDiff::RightOnly(row), false) => Some(row),
        (RowDiff::Modified { left, .. }, true) | (RowDiff::Modified { right: left, .. }, false) => {
            Some(left)
        }
        _ => None,
    };
    let mut values = serde_json::Map::new();
    if let Some(row) = row {
        for (index, column) in plan.columns.iter().enumerate() {
            if let Some(value) = row.values.get(index) {
                values.insert(column.name.clone(), value_json(value));
            }
        }
    }
    values
}

fn cell_text(diff: &RowDiff, index: usize) -> String {
    match diff {
        RowDiff::LeftOnly(row) => row.values.get(index).map(value_text).unwrap_or_default(),
        RowDiff::RightOnly(row) => row.values.get(index).map(value_text).unwrap_or_default(),
        RowDiff::Modified {
            left,
            right,
            diff_cols,
            ..
        } => {
            let is_diff = diff_cols.contains(&(index as u16));
            let left = left.values.get(index);
            let right = right.values.get(index);
            if is_diff {
                format!(
                    "{} -> {}",
                    left.map(value_text).unwrap_or_default(),
                    right.map(value_text).unwrap_or_default()
                )
            } else {
                left.map(value_text).unwrap_or_default()
            }
        }
    }
}

fn value_text(value: &CanonicalValue) -> String {
    match value {
        CanonicalValue::Null => "NULL".to_string(),
        CanonicalValue::Bool(value) => value.to_string(),
        CanonicalValue::Int(value) => value.to_string(),
        CanonicalValue::Decimal(value) => value.to_string(),
        CanonicalValue::FloatBits(bits) => format!("{:?}", f64::from_bits(*bits)),
        CanonicalValue::Text(text) => text.to_string(),
        CanonicalValue::Bytes(bytes) => format!("<{} bytes>", bytes.len()),
        CanonicalValue::LargeBlob { byte_len, .. } => format!("<blob {byte_len} bytes>"),
        CanonicalValue::LargeBlobSize { byte_len } => {
            format!("<blob {byte_len} bytes, solo tamaño>")
        }
        CanonicalValue::TimestampMicros(value) => value.to_string(),
    }
}

fn value_json(value: &CanonicalValue) -> serde_json::Value {
    use serde_json::Value;
    match value {
        CanonicalValue::Null => Value::Null,
        CanonicalValue::Bool(value) => Value::Bool(*value),
        CanonicalValue::Int(value) => Value::String(value.to_string()),
        CanonicalValue::Decimal(value) => Value::String(value.to_string()),
        CanonicalValue::FloatBits(bits) => Value::String(format!("{:?}", f64::from_bits(*bits))),
        CanonicalValue::Text(text) => Value::String(text.to_string()),
        CanonicalValue::Bytes(bytes) => Value::String(format!("0x{}", hex(bytes))),
        CanonicalValue::LargeBlob { byte_len, .. } => {
            Value::String(format!("<blob {byte_len} bytes>"))
        }
        CanonicalValue::LargeBlobSize { byte_len } => {
            Value::String(format!("<blob {byte_len} bytes, solo tamaño>"))
        }
        CanonicalValue::TimestampMicros(value) => Value::String(value.to_string()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatos_y_escapes_basicos() {
        assert_eq!(
            ReportFormat::from_path(Path::new("a.csv")),
            ReportFormat::Csv
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("a.JSON")),
            ReportFormat::Json
        );
        assert_eq!(
            ReportFormat::from_path(Path::new("a.html")),
            ReportFormat::Html
        );
        assert_eq!(csv_escape("a,b"), "\"a,b\"");
        assert_eq!(csv_escape("a\"b"), "\"a\"\"b\"");
        assert_eq!(html_escape("<a&b>"), "&lt;a&amp;b&gt;");
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::db::diff::{DataDiffOptions, DiffColumn, DiffMode, KeyColumn, RowDiff, StreamRow};
    use crate::db::model::{CanonicalType, CanonicalValue};
    use sqlx::Connection;

    fn plan() -> DataDiffPlan {
        DataDiffPlan {
            left_schema: "main".to_string(),
            right_schema: "main".to_string(),
            left_table: "t".to_string(),
            right_table: "t".to_string(),
            columns: vec![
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
        }
    }

    fn row(id: i128, name: &str) -> StreamRow {
        StreamRow {
            pk: vec![CanonicalValue::Int(id)].into_boxed_slice(),
            values: vec![CanonicalValue::Int(id), CanonicalValue::Text(name.into())]
                .into_boxed_slice(),
            row_hash: [0; 32],
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn escribe_los_tres_formatos_por_lotes() {
        let store = DiffStore::create().expect("crear almacén");
        store.init().await.expect("inicializar");
        let mut conn = store.open().await.expect("conectar");
        store
            .insert_batch(
                &mut conn,
                &[
                    RowDiff::LeftOnly(row(1, "nuevo")),
                    RowDiff::RightOnly(row(2, "borrar")),
                    RowDiff::Modified {
                        pk: vec![CanonicalValue::Int(3)].into_boxed_slice(),
                        left: row(3, "después"),
                        right: row(3, "antes"),
                        diff_cols: vec![1],
                    },
                ],
            )
            .await
            .expect("insertar");
        let _ = conn.close().await;

        let context = ReportContext {
            generated_at: "2026-01-01 00:00".to_string(),
            left: "izq".to_string(),
            right: "der".to_string(),
            direction: "izquierda -> derecha".to_string(),
            left_schema: "main".to_string(),
            right_schema: "main".to_string(),
            table: "t".to_string(),
            tables: vec![ReportTable {
                name: "t".to_string(),
                status: "modificada".to_string(),
                columns: 2,
            }],
            stats: DiffStats {
                mode: DiffMode::Merge,
                left_only: 1,
                right_only: 1,
                modified: 1,
                ..DiffStats::default()
            },
            checksum: None,
            warnings: vec!["advertencia <html>".to_string()],
            blob_mode: "hash".to_string(),
            keyless_mode: "exacta".to_string(),
            trim_trailing_spaces: false,
            excluded_columns: Vec::new(),
        };
        let plan = plan();
        let handle = tokio::runtime::Handle::current();
        let dir = tempfile::tempdir().expect("temporal");
        let store = std::sync::Arc::new(store);
        for format in [ReportFormat::Csv, ReportFormat::Json, ReportFormat::Html] {
            let path = dir.path().join(format!("informe.{}", format.extension()));
            let handle = handle.clone();
            let plan = plan.clone();
            let path_clone = path.clone();
            let context = context.clone();
            let store_clone = store.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                write_report(format, &path_clone, &context, &plan, &store_clone, &handle)
            })
            .await
            .expect("tarea de informe");
            let outcome = outcome.expect("informe");
            assert_eq!(outcome.rows, 3);
            let text = std::fs::read_to_string(&path).expect("leer informe");
            assert!(text.contains("después") && text.contains("antes"));
            match format {
                ReportFormat::Csv => {
                    assert!(text.contains("estado,clave,id,name"));
                    assert!(text.contains("modificada"));
                }
                ReportFormat::Json => {
                    let value: serde_json::Value =
                        serde_json::from_str(&text).expect("JSON válido");
                    assert_eq!(value["diferencias"].as_array().expect("filas").len(), 3);
                    assert_eq!(value["metadatos"]["advertencias"][0], "advertencia <html>");
                }
                ReportFormat::Html => {
                    assert!(text.contains("<table>"));
                    assert!(text.contains("advertencia &lt;html&gt;"));
                }
            }
        }
    }
}
