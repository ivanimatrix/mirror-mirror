//! Comparación de carpetas/archivos y generación del informe para el CLI.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::Serialize;

use crate::cli::{DiffArgs, ReportFormat};
use crate::remote::{self, Spec};
use crate::scan::{self, Entry, Status};
use crate::structured_diff;

/// Tamaño máximo de un archivo estructurado que se normaliza en modo semántico.
const SEMANTIC_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Informe de una comparación de carpetas o archivos.
#[derive(Debug, Serialize)]
pub struct FileReport {
    pub left: String,
    pub right: String,
    pub semantic: bool,
    pub identical: bool,
    pub summary: FileSummary,
    pub entries: Vec<FileEntry>,
}

/// Recuento por estado.
#[derive(Debug, Default, Serialize)]
pub struct FileSummary {
    pub total: usize,
    pub same: usize,
    pub different: usize,
    pub left_only: usize,
    pub right_only: usize,
    pub meta_only: usize,
    pub eol_only: usize,
}

/// Entrada del informe.
#[derive(Debug, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub kind: &'static str,
    pub status: &'static str,
    pub left_size: Option<u64>,
    pub right_size: Option<u64>,
}

impl FileReport {
    fn has_differences(&self) -> bool {
        !self.identical
    }
}

/// Ejecuta el subcomando `diff`.
pub fn run(args: DiffArgs) -> Result<bool, String> {
    let report = compare(&args)?;
    let rendered = render(&report, args.format)?;

    match &args.output {
        Some(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                fs::create_dir_all(parent)
                    .map_err(|error| format!("no se pudo crear «{}»: {error}", parent.display()))?;
            }
            crate::fsio::write_atomic(path, rendered.as_bytes())
                .map_err(|error| format!("no se pudo escribir «{}»: {error}", path.display()))?;
            println!("Informe escrito en {}", path.display());
        }
        None => print!("{rendered}"),
    }

    Ok(report.has_differences())
}

/// Compara dos rutas y construye el informe.
pub fn compare(args: &DiffArgs) -> Result<FileReport, String> {
    let left_meta = fs::metadata(&args.left)
        .map_err(|error| format!("no se pudo leer «{}»: {error}", args.left.display()))?;
    let right_meta = fs::metadata(&args.right)
        .map_err(|error| format!("no se pudo leer «{}»: {error}", args.right.display()))?;

    match (left_meta.is_dir(), right_meta.is_dir()) {
        (true, true) => compare_directories(args),
        (false, false) => compare_files(args),
        _ => Err(format!(
            "«{}» y «{}» deben ser ambos carpetas o ambos archivos",
            args.left.display(),
            args.right.display()
        )),
    }
}

fn compare_directories(args: &DiffArgs) -> Result<FileReport, String> {
    let mut left = remote::connect(&Spec::Local(args.left.clone()))?;
    let mut right = remote::connect(&Spec::Local(args.right.clone()))?;
    let cancel = AtomicBool::new(false);
    let mut entries = scan::compare(
        &mut *left,
        &mut *right,
        false,
        false,
        &std::collections::HashSet::new(),
        &std::collections::HashSet::new(),
        &[],
        &[],
        &cancel,
    )?;

    if args.semantic {
        apply_semantic(&mut entries, &args.left, &args.right);
        refresh_flags(&mut entries);
    }

    Ok(build_report(args, entries))
}

fn compare_files(args: &DiffArgs) -> Result<FileReport, String> {
    let left_meta = fs::metadata(&args.left)
        .map_err(|error| format!("no se pudo leer «{}»: {error}", args.left.display()))?;
    let right_meta = fs::metadata(&args.right)
        .map_err(|error| format!("no se pudo leer «{}»: {error}", args.right.display()))?;

    let mut status = if files_equal(&args.left, &args.right)
        .map_err(|error| format!("no se pudieron comparar los archivos: {error}"))?
    {
        Status::Same
    } else {
        Status::Different
    };

    if args.semantic && status == Status::Different {
        match semantic_equal(&args.left, &args.right) {
            Some(true) => status = Status::Same,
            Some(false) => status = Status::Different,
            None => {}
        }
    }

    let entry = Entry {
        rel: file_name(&args.left),
        is_dir: false,
        depth: 0,
        left: Some(scan::Meta {
            size: left_meta.len(),
            modified: left_meta.modified().ok(),
            mode: None,
        }),
        right: Some(scan::Meta {
            size: right_meta.len(),
            modified: right_meta.modified().ok(),
            mode: None,
        }),
        status,
        text_diff: status == Status::Different,
        has_diff: status != Status::Same,
        relocation: None,
        pending: false,
        excluded: false,
    };

    Ok(build_report(args, vec![entry]))
}

/// Comparación por bloques, sin cargar los archivos completos en memoria.
fn files_equal(left: &Path, right: &Path) -> std::io::Result<bool> {
    let mut left = BufReader::new(File::open(left)?);
    let mut right = BufReader::new(File::open(right)?);
    let mut left_buf = vec![0u8; 64 * 1024];
    let mut right_buf = vec![0u8; 64 * 1024];
    loop {
        let left_len = read_full(&mut left, &mut left_buf)?;
        let right_len = read_full(&mut right, &mut right_buf)?;
        if left_len != right_len || left_buf[..left_len] != right_buf[..right_len] {
            return Ok(false);
        }
        if left_len == 0 {
            return Ok(true);
        }
    }
}

fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buffer.len() {
        match reader.read(&mut buffer[total..]) {
            Ok(0) => break,
            Ok(read) => total += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(total)
}

fn file_name(path: &Path) -> PathBuf {
    path.file_name()
        .map(PathBuf::from)
        .unwrap_or_else(|| path.to_path_buf())
}

/// Normaliza dos archivos estructurados y comprueba si su contenido canónico
/// coincide. `None` indica que no se pudo aplicar el diff semántico.
fn semantic_equal(left: &Path, right: &Path) -> Option<bool> {
    let left_text = read_structured(left)?;
    let right_text = read_structured(right)?;
    let normalized = structured_diff::normalize_pair(
        &left_text,
        &right_text,
        &left.to_string_lossy(),
        &right.to_string_lossy(),
    )
    .ok()?;
    Some(normalized.0 == normalized.1)
}

fn read_structured(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if metadata.len() > SEMANTIC_MAX_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn apply_semantic(entries: &mut [Entry], left_root: &Path, right_root: &Path) {
    for entry in entries.iter_mut() {
        if entry.is_dir || entry.status != Status::Different {
            continue;
        }
        let left = left_root.join(&entry.rel);
        let right = right_root.join(&entry.rel);
        if semantic_equal(&left, &right) == Some(true) {
            entry.status = Status::Same;
            entry.text_diff = false;
        }
    }
}

/// Recalcula `has_diff` y las carpetas que contienen diferencias tras aplicar
/// el diff semántico.
fn refresh_flags(entries: &mut [Entry]) {
    let mut dirty: HashSet<PathBuf> = HashSet::new();
    for entry in entries.iter() {
        if entry.status == Status::Same {
            continue;
        }
        for ancestor in entry.rel.ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() {
                break;
            }
            dirty.insert(ancestor.to_path_buf());
        }
    }
    for entry in entries.iter_mut() {
        entry.has_diff = entry.status != Status::Same || dirty.contains(&entry.rel);
    }
}

fn build_report(args: &DiffArgs, entries: Vec<Entry>) -> FileReport {
    let rows: Vec<FileEntry> = entries.iter().map(entry_row).collect();
    let summary = summarize(&entries);
    // La comparación de archivos individuales usa una sola entrada; en ambos
    // casos basta con que ninguna entrada difiera.
    let identical = entries.iter().all(|entry| entry.status == Status::Same);
    FileReport {
        left: args.left.display().to_string(),
        right: args.right.display().to_string(),
        semantic: args.semantic,
        identical,
        summary,
        entries: rows,
    }
}

fn entry_row(entry: &Entry) -> FileEntry {
    FileEntry {
        path: entry.rel.to_string_lossy().replace('\\', "/"),
        kind: if entry.is_dir { "directory" } else { "file" },
        status: status_key(entry.status),
        left_size: entry.left.as_ref().map(|meta| meta.size),
        right_size: entry.right.as_ref().map(|meta| meta.size),
    }
}

fn summarize(entries: &[Entry]) -> FileSummary {
    let mut summary = FileSummary::default();
    for entry in entries.iter().filter(|entry| !entry.is_dir) {
        summary.total += 1;
        match entry.status {
            Status::Same => summary.same += 1,
            Status::Different => summary.different += 1,
            Status::LeftOnly => summary.left_only += 1,
            Status::RightOnly => summary.right_only += 1,
            Status::MetaOnly => summary.meta_only += 1,
            Status::EolOnly => summary.eol_only += 1,
        }
    }
    summary
}

fn status_key(status: Status) -> &'static str {
    match status {
        Status::Same => "same",
        Status::Different => "different",
        Status::LeftOnly => "left_only",
        Status::RightOnly => "right_only",
        Status::MetaOnly => "meta_only",
        Status::EolOnly => "eol_only",
    }
}

fn status_label(status: Status) -> &'static str {
    match status {
        Status::Same => "Igual",
        Status::Different => "Diferente",
        Status::LeftOnly => "Solo izquierda",
        Status::RightOnly => "Solo derecha",
        Status::MetaOnly => "Solo metadatos",
        Status::EolOnly => "Solo saltos de línea",
    }
}

fn render(report: &FileReport, format: ReportFormat) -> Result<String, String> {
    match format {
        ReportFormat::Text => Ok(render_text(report)),
        ReportFormat::Json => serde_json::to_string_pretty(report)
            .map(|json| format!("{json}\n"))
            .map_err(|error| format!("no se pudo serializar el informe JSON: {error}")),
        ReportFormat::Html => Ok(render_html(report)),
    }
}

fn render_text(report: &FileReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Izquierda: {}", report.left);
    let _ = writeln!(out, "Derecha:   {}", report.right);
    if report.semantic {
        let _ = writeln!(out, "Diff semántico: activado");
    }
    out.push('\n');

    if report.identical {
        out.push_str("Sin diferencias.\n");
    } else {
        let _ = writeln!(out, "Diferencias:");
        for entry in report.entries.iter().filter(|entry| entry.status != "same") {
            let label = match entry.status {
                "different" => status_label(Status::Different),
                "left_only" => status_label(Status::LeftOnly),
                "right_only" => status_label(Status::RightOnly),
                "meta_only" => status_label(Status::MetaOnly),
                "eol_only" => status_label(Status::EolOnly),
                _ => entry.status,
            };
            let _ = writeln!(out, "  {label:<20} {}", entry.path);
        }
    }

    let summary = &report.summary;
    let _ = writeln!(
        out,
        "\nResumen: {} archivo(s); iguales {}, diferentes {}, solo izquierda {}, \
solo derecha {}, solo metadatos {}, solo saltos de línea {}.",
        summary.total,
        summary.same,
        summary.different,
        summary.left_only,
        summary.right_only,
        summary.meta_only,
        summary.eol_only
    );
    out
}

fn render_html(report: &FileReport) -> String {
    let title = if report.identical {
        "Sin diferencias"
    } else {
        "Diferencias detectadas"
    };
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<!DOCTYPE html>
<html lang="es">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>mirror-mirror — {title}</title>
<style>
:root {{ color-scheme: light dark; }}
body {{ font-family: system-ui, -apple-system, "Segoe UI", sans-serif; margin: 2rem; line-height: 1.5; }}
h1 {{ font-size: 1.4rem; margin: 0 0 .35rem; }}
.paths {{ color: #667; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: .85rem; }}
.badge {{ display: inline-block; padding: .2rem .55rem; border-radius: 999px; font-weight: 600; font-size: .8rem; }}
.ok {{ background: #d7f5df; color: #135c2c; }}
.bad {{ background: #ffe0e0; color: #7a1616; }}
table {{ border-collapse: collapse; width: 100%; margin-top: 1.25rem; font-size: .9rem; }}
th, td {{ text-align: left; padding: .45rem .6rem; border-bottom: 1px solid #ddd6; }}
th {{ position: sticky; top: 0; background: Canvas; }}
td.status {{ white-space: nowrap; font-weight: 600; }}
tr.different td.status, tr.left_only td.status, tr.right_only td.status {{ color: #b42318; }}
tr.meta_only td.status, tr.eol_only td.status {{ color: #9a6700; }}
.summary {{ display: flex; flex-wrap: wrap; gap: .5rem 1.25rem; margin-top: 1rem; font-size: .85rem; color: #556; }}
code {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }}
</style>
</head>
<body>
<h1>{title}</h1>
<p class="paths">Izquierda: <code>{left}</code><br>Derecha: <code>{right}</code></p>
"#,
        title = escape_html(title),
        left = escape_html(&report.left),
        right = escape_html(&report.right)
    );

    if report.semantic {
        out.push_str("<p><span class=\"badge ok\">Diff semántico</span></p>\n");
    } else if report.identical {
        out.push_str("<p><span class=\"badge ok\">Igual</span></p>\n");
    } else {
        out.push_str("<p><span class=\"badge bad\">Con diferencias</span></p>\n");
    }

    let _ = writeln!(
        out,
        "<div class=\"summary\"><span>Archivos: <strong>{}</strong></span>\
<span>Iguales: <strong>{}</strong></span>\
<span>Diferentes: <strong>{}</strong></span>\
<span>Solo izquierda: <strong>{}</strong></span>\
<span>Solo derecha: <strong>{}</strong></span>\
<span>Solo metadatos: <strong>{}</strong></span>\
<span>Solo saltos de línea: <strong>{}</strong></span></div>",
        report.summary.total,
        report.summary.same,
        report.summary.different,
        report.summary.left_only,
        report.summary.right_only,
        report.summary.meta_only,
        report.summary.eol_only
    );

    out.push_str(
        "<table>\n<thead><tr><th>Estado</th><th>Ruta</th><th>Tipo</th>\
<th>Izquierda</th><th>Derecha</th></tr></thead>\n<tbody>\n",
    );
    for entry in report.entries.iter().filter(|entry| entry.status != "same") {
        let label = match entry.status {
            "different" => status_label(Status::Different),
            "left_only" => status_label(Status::LeftOnly),
            "right_only" => status_label(Status::RightOnly),
            "meta_only" => status_label(Status::MetaOnly),
            "eol_only" => status_label(Status::EolOnly),
            other => other,
        };
        let _ = writeln!(
            out,
            "<tr class=\"{}\"><td class=\"status\">{}</td><td><code>{}</code></td>\
<td>{}</td><td>{}</td><td>{}</td></tr>",
            entry.status,
            escape_html(label),
            escape_html(&entry.path),
            if entry.kind == "directory" {
                "Carpeta"
            } else {
                "Archivo"
            },
            size_text(entry.left_size),
            size_text(entry.right_size)
        );
    }
    out.push_str("</tbody>\n</table>\n</body>\n</html>\n");
    out
}

fn size_text(size: Option<u64>) -> String {
    match size {
        Some(size) => format!("{size} B"),
        None => "—".to_string(),
    }
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::ReportFormat;
    use std::io::Write;

    fn write_file(dir: &Path, name: &str, text: &str) {
        let path = dir.join(name);
        let mut file = fs::File::create(path).expect("crear archivo de prueba");
        file.write_all(text.as_bytes())
            .expect("escribir archivo de prueba");
    }

    fn args(left: PathBuf, right: PathBuf, semantic: bool) -> DiffArgs {
        DiffArgs {
            left,
            right,
            semantic,
            format: ReportFormat::Json,
            output: None,
        }
    }

    #[test]
    fn compara_carpetas_y_detecta_diferencias() {
        let root = tempfile::tempdir().expect("carpeta temporal");
        let left = root.path().join("izq");
        let right = root.path().join("der");
        fs::create_dir_all(&left).expect("crear izquierda");
        fs::create_dir_all(&right).expect("crear derecha");
        write_file(&left, "igual.txt", "mismo\n");
        write_file(&right, "igual.txt", "mismo\n");
        write_file(&left, "cambio.txt", "uno\n");
        write_file(&right, "cambio.txt", "dos\n");
        write_file(&left, "solo_izq.txt", "x\n");

        let report = compare(&args(left, right, false)).expect("comparar carpetas");
        assert!(!report.identical);
        assert_eq!(report.summary.different, 1);
        assert_eq!(report.summary.left_only, 1);
        assert_eq!(report.summary.same, 1);
    }

    #[test]
    fn el_diff_semantico_ignora_el_orden_de_claves_json() {
        let root = tempfile::tempdir().expect("carpeta temporal");
        let left = root.path().join("izq");
        let right = root.path().join("der");
        fs::create_dir_all(&left).expect("crear izquierda");
        fs::create_dir_all(&right).expect("crear derecha");
        write_file(&left, "datos.json", "{\"b\": 2, \"a\": 1}\n");
        write_file(&right, "datos.json", "{\n  \"a\": 1,\n  \"b\": 2\n}\n");

        let raw = compare(&args(left.clone(), right.clone(), false)).expect("diff crudo");
        assert!(
            !raw.identical,
            "sin modo semántico el orden de claves difiere"
        );

        let semantic = compare(&args(left, right, true)).expect("diff semántico");
        assert!(semantic.identical, "con modo semántico debe ser idéntico");
        assert_eq!(semantic.summary.same, 1);
    }

    #[test]
    fn compara_dos_archivos_individuales() {
        let root = tempfile::tempdir().expect("carpeta temporal");
        let left = root.path().join("a.txt");
        let right = root.path().join("b.txt");
        write_file(root.path(), "a.txt", "hola\n");
        write_file(root.path(), "b.txt", "hola\n");

        let report = compare(&args(left, right, false)).expect("comparar archivos");
        assert!(report.identical);
        assert_eq!(report.summary.total, 1);
    }

    #[test]
    fn el_informe_html_escapa_rutas() {
        let report = FileReport {
            left: "<izq>".into(),
            right: "der".into(),
            semantic: false,
            identical: false,
            summary: FileSummary {
                total: 1,
                different: 1,
                ..Default::default()
            },
            entries: vec![FileEntry {
                path: "<script>.txt".into(),
                kind: "file",
                status: "different",
                left_size: Some(1),
                right_size: Some(2),
            }],
        };
        let html = render_html(&report);
        assert!(html.contains("&lt;script&gt;.txt"));
        assert!(!html.contains("<script>.txt"));
    }
}
