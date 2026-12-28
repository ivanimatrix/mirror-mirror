//! Visor de scripts SQL y generación incremental a archivo.
//!
//! El texto no se mantiene completo en memoria: se escribe en un temporal y se
//! indexa por líneas en un archivo de offsets. El visor lee solo las líneas
//! visibles.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{self, text::LayoutJob, FontId, RichText, TextFormat, Ui};
use tokio::runtime::Handle;

use crate::db::diff::{
    write_ddl_script, DiffMode, DmlScriptBuilder, FileSink, ScriptSink, SyncDirection, SyncOptions,
    DEFAULT_INSERT_BATCH_SIZE,
};
use crate::db::{DbError, DiffStore, SchemaMeta};
use crate::highlight::{self, Highlighted};

use super::state::ScriptAction;

const HIGHLIGHT_LIMIT: u64 = 1024 * 1024;
/// Tamaño máximo para copiar el script completo al portapapeles.
const COPY_LIMIT: u64 = 8 * 1024 * 1024;
/// Filas leídas del almacén por lote al generar el DML.
const DML_BATCH: usize = 1_000;

static SCRIPT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Script generado en un archivo temporal, con su índice de líneas.
///
/// El texto nunca se mantiene completo en memoria: el visor lee solo las
/// líneas visibles desde el archivo y el índice ocupa 8 bytes por línea en
/// otro archivo temporal.
pub(super) struct ScriptFile {
    pub(super) path: PathBuf,
    pub(super) offsets_path: PathBuf,
    pub(super) bytes: u64,
    pub(super) total_lines: usize,
    pub(super) max_chars: usize,
    pub(super) warnings: Vec<String>,
    pub(super) statements: usize,
    /// Texto completo solo si es pequeño (para resaltado y compatibilidad).
    pub(super) small_text: Option<String>,
}

impl Drop for ScriptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(&self.offsets_path);
    }
}

#[cfg(test)]
impl ScriptFile {
    pub(super) fn for_tests(sql: &str, warnings: Vec<String>, statements: usize) -> Self {
        let sequence = SCRIPT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(crate::trf!("mirror-mirror-script-test-{}-{sequence}.sql", _0 = std::process::id(), sequence = sequence));
        let offsets_path = path.with_extension("sql.idx");
        std::fs::write(&path, sql).expect("escribir script de prueba");
        let (bytes, total_lines, max_chars, small_text) =
            index_script(&path, &offsets_path).expect("indexar script de prueba");
        Self {
            path,
            offsets_path,
            bytes,
            total_lines,
            max_chars,
            warnings,
            statements,
            small_text,
        }
    }
}

pub(super) struct ScriptViewer {
    pub(super) file: ScriptFile,
    pub(super) warnings: Vec<String>,
    pub(super) statements: usize,
    pub(super) highlighted: Option<Highlighted>,
    pub(super) open: bool,
    pub(super) saved: Option<String>,
}

impl ScriptViewer {
    pub(super) fn new(file: ScriptFile) -> Self {
        let highlighted = file
            .small_text
            .as_ref()
            .and_then(|text| highlight::highlight(text, "sincronizacion.sql"));
        Self {
            warnings: file.warnings.clone(),
            statements: file.statements,
            file,
            highlighted,
            open: true,
            saved: None,
        }
    }

    /// Texto completo (solo si el script es pequeño).
    #[cfg(test)]
    pub(super) fn text(&self) -> &str {
        self.file.small_text.as_deref().unwrap_or("")
    }

    #[cfg(test)]
    pub(super) fn line_count(&self) -> usize {
        self.file.total_lines
    }

    fn total_lines(&self) -> usize {
        self.file.total_lines
    }

    fn can_copy(&self) -> bool {
        self.file.bytes <= COPY_LIMIT
    }

    /// Copia el script completo al portapapeles si su tamaño es razonable.
    pub(super) fn copy_text(&self) -> Option<String> {
        if let Some(text) = &self.file.small_text {
            return Some(text.clone());
        }
        if !self.can_copy() {
            return None;
        }
        std::fs::read_to_string(&self.file.path).ok()
    }

    fn statement_counts(&self) -> (usize, usize) {
        let Some(text) = self.file.small_text.as_deref() else {
            return (0, 0);
        };
        let mut ddl = 0;
        let mut dml = 0;
        for line in text.lines() {
            let head = line.trim_start().to_ascii_uppercase();
            if head.starts_with("CREATE")
                || head.starts_with("ALTER")
                || head.starts_with("DROP")
                || head.starts_with("COMMENT")
            {
                ddl += 1;
            } else if head.starts_with("INSERT")
                || head.starts_with("UPDATE")
                || head.starts_with("DELETE")
                || head.starts_with("MERGE")
            {
                dml += 1;
            }
        }
        (ddl, dml)
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ScriptAction {
        let mut action = ScriptAction::default();
        let mut open = self.open;
        let palette = crate::ui::ThemePalette::from_mode(if ctx.style().visuals.dark_mode {
            crate::ui::ThemeMode::Dark
        } else {
            crate::ui::ThemeMode::Light
        });
        egui::Window::new(crate::i18n::tr("Script SQL de sincronización"))
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([940.0, 660.0])
            .fade_in(false)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let button = |label: &str| {
                        egui::Button::new(
                            RichText::new(label)
                                .size(10.5)
                                .color(palette.text_primary),
                        )
                        .fill(palette.bg_elevated)
                        .rounding(3.0)
                        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
                    };
                    let copy = ui
                        .add_enabled(self.can_copy(), button(crate::i18n::tr("Copy SQL")))
                        .on_hover_text(if self.can_copy() {
                            crate::i18n::tr("Copia el script completo.")
                        } else {
                            crate::i18n::tr("El script es demasiado grande para copiarlo al portapapeles; guárdalo como archivo.")
                        });
                    if copy.clicked() {
                        action.copy = true;
                    }
                    if ui.add(button(crate::i18n::tr("Export .sql…"))).clicked() {
                        action.save = true;
                    }
                    ui.separator();
                    let (ddl, dml) = self.statement_counts();
                    ui.label(
                        RichText::new(crate::trf!("{} sentencia(s) · {ddl} DDL / {dml} DML", _0 = self.statements, ddl = ddl, dml = dml))
                        .size(10.5)
                        .color(palette.text_secondary),
                    );
                    ui.label(
                        RichText::new(crate::trf!("{} línea(s) · {}", _0 = self.file.total_lines, _1 = format_bytes(self.file.bytes)))
                        .size(10.5)
                        .color(palette.text_muted),
                    );
                    if let Some(saved) = &self.saved {
                        ui.label(
                            RichText::new(saved)
                                .size(10.5)
                                .color(palette.text_muted),
                        );
                    }
                });
                if !self.warnings.is_empty() {
                    egui::CollapsingHeader::new(crate::trf!("Advertencias antes de ejecutar ({})", _0 = self.warnings.len()))
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("db-script-warnings")
                            .auto_shrink([false, true])
                            .max_height(180.0)
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                            )
                            .show(ui, |ui| {
                                for warning in &self.warnings {
                                    ui.label(format!("- {warning}", warning = warning));
                                }
                            });
                    });
                }
                ui.separator();
                self.show_sql(ui);
            });
        self.open = open;
        if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            action.close = true;
        }
        action
    }

    fn show_sql(&self, ui: &mut Ui) {
        if self.total_lines() == 0 {
            ui.label(RichText::new(crate::i18n::tr("(el script está vacío)")).weak());
            return;
        }
        let dark = ui.visuals().dark_mode;
        let palette = crate::ui::ThemePalette::from_mode(if dark {
            crate::ui::ThemeMode::Dark
        } else {
            crate::ui::ThemeMode::Light
        });
        let font = FontId::monospace(12.0);
        let min_width = self.file.max_chars as f32 * 7.2 + 44.0;
        let mut file = match File::open(&self.file.path) {
            Ok(file) => file,
            Err(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    crate::trf!("No se pudo abrir el script: {error}", error = error),
                );
                return;
            }
        };
        let mut offsets = match File::open(&self.file.offsets_path) {
            Ok(file) => file,
            Err(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    crate::trf!("No se pudo abrir el índice del script: {error}", error = error),
                );
                return;
            }
        };
        let total_lines = self.total_lines();
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show_rows(ui, 18.0, total_lines, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(line) = read_line(&mut file, &mut offsets, index, self.file.bytes)
                    else {
                        continue;
                    };
                    let background = if line.starts_with("+++") || line.starts_with("---") {
                        egui::Color32::TRANSPARENT
                    } else if line.starts_with('+') {
                        palette.diff_add_bg
                    } else if line.starts_with('-') {
                        palette.diff_del_bg
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(min_width.max(ui.available_width()), 18.0),
                        egui::Sense::hover(),
                    );
                    if background != egui::Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 0.0, background);
                    }
                    let mut job = LayoutJob::default();
                    job.wrap.max_width = f32::INFINITY;
                    job.append(
                        &format!("{:>4} ", index + 1),
                        0.0,
                        TextFormat {
                            font_id: font.clone(),
                            color: palette.text_muted,
                            ..Default::default()
                        },
                    );
                    if let Some(spans) = self
                        .highlighted
                        .as_ref()
                        .and_then(|highlight| highlight.lines.get(index))
                    {
                        for span in spans.iter() {
                            job.append(
                                &span.text,
                                0.0,
                                TextFormat {
                                    font_id: font.clone(),
                                    color: if dark { span.dark } else { span.light },
                                    ..Default::default()
                                },
                            );
                        }
                    } else {
                        job.append(
                            &line,
                            0.0,
                            TextFormat {
                                font_id: font.clone(),
                                color: palette.text_primary,
                                ..Default::default()
                            },
                        );
                    }
                    let galley = ui.fonts(|fonts| fonts.layout_job(job));
                    ui.painter().galley(
                        egui::pos2(rect.left() + 4.0, rect.top()),
                        galley,
                        ui.visuals().text_color(),
                    );
                }
            });
    }
}

fn read_line(file: &mut File, offsets: &mut File, index: usize, bytes: u64) -> Option<String> {
    let start = read_offset(offsets, index)?;
    let end = read_offset(offsets, index + 1).unwrap_or(bytes);
    if end <= start || end > bytes {
        return Some(String::new());
    }
    let len = usize::try_from(end - start).ok()?;
    let mut buffer = vec![0u8; len];
    file.seek(SeekFrom::Start(start)).ok()?;
    file.read_exact(&mut buffer).ok()?;
    let mut text = String::from_utf8_lossy(&buffer).into_owned();
    while text.ends_with('\n') || text.ends_with('\r') {
        text.pop();
    }
    Some(text)
}

fn read_offset(offsets: &mut File, index: usize) -> Option<u64> {
    let mut raw = [0u8; 8];
    offsets.seek(SeekFrom::Start((index as u64) * 8)).ok()?;
    offsets.read_exact(&mut raw).ok()?;
    Some(u64::from_le_bytes(raw))
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B", bytes = bytes)
    }
}

/// Genera el script en disco y lo indexa línea a línea.
///
/// Se ejecuta en un hilo de fondo con el `Handle` del runtime de la interfaz;
/// las diferencias se leen por lotes del almacén temporal.
#[allow(clippy::too_many_arguments)]
pub(super) fn generate_script_file(
    handle: &Handle,
    left: &SchemaMeta,
    right: &SchemaMeta,
    plan: Option<&crate::db::diff::DataDiffPlan>,
    store: Option<&DiffStore>,
    direction: SyncDirection,
    include_dml: bool,
    include_ddl: bool,
    dml_requested: bool,
) -> Result<ScriptFile, DbError> {
    let options = SyncOptions {
        direction,
        insert_batch_size: DEFAULT_INSERT_BATCH_SIZE,
        include_ddl,
        include_dml,
    };
    let (source, target) = match direction {
        SyncDirection::LeftToRight => (left, right),
        SyncDirection::RightToLeft => (right, left),
    };
    let sequence = SCRIPT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let path = std::env::temp_dir().join(format!("mirror-mirror-script-{}-{sequence}-{nanos}.sql", std::process::id(), sequence = sequence, nanos = nanos));
    let offsets_path = path.with_extension("sql.idx");
    let cleanup = (path.clone(), offsets_path.clone());

    let result = (|| -> Result<ScriptFile, DbError> {
        let file = File::create(&path)
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo crear el script: {error}", error = error)))?;
        let mut sink = FileSink::new(BufWriter::new(file));
        sink.begin()?;
        if include_ddl {
            write_ddl_script(source, target, &mut sink)?;
        }
        if dml_requested && !include_dml {
            if let Some(plan) = plan {
                let label = match plan.mode {
                    DiffMode::Exact => crate::i18n::tr("exacta (multiconjunto)"),
                    DiffMode::Checksum => crate::i18n::tr("checksum (probabilística)"),
                    DiffMode::Merge => "merge",
                };
                sink.comment(&crate::trf!("-- DML omitido: la tabla no tiene clave única (comparación {label}).", label = label))?;
                sink.warn(crate::trf!("No se generó DML por fila: sin clave única no existe un WHERE seguro. Comparación usada: {label}.", label = label));
            }
        }
        if include_dml {
            let Some(plan) = plan else {
                return Err(DbError::SyncGen(
                    crate::i18n::tr("no hay un plan de datos para generar el DML").to_string(),
                ));
            };
            let mut builder = DmlScriptBuilder::new(plan, target.engine, &options, &mut sink);
            builder.write_header()?;
            match store {
                Some(store) => {
                    let mut cursor = 0i64;
                    loop {
                        let batch = handle.block_on(store.batch_after(cursor, DML_BATCH))?;
                        if batch.is_empty() {
                            break;
                        }
                        for (id, diff) in &batch {
                            builder.push(diff)?;
                            cursor = *id;
                        }
                    }
                }
                None => {
                    return Err(DbError::SyncGen(
                        crate::i18n::tr("la comparación no tiene almacén de diferencias").to_string(),
                    ));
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
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo vaciar el script: {error}", error = error)))?;
        let file = writer
            .into_inner()
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo cerrar el script: {error}", error = error)))?;
        file.sync_all().map_err(|error| {
            DbError::SyncGen(crate::trf!("no se pudo sincronizar el script: {error}", error = error))
        })?;
        drop(file);

        let (bytes, total_lines, max_chars, small_text) = index_script(&path, &offsets_path)?;
        Ok(ScriptFile {
            path,
            offsets_path,
            bytes,
            total_lines,
            max_chars,
            warnings,
            statements,
            small_text,
        })
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&cleanup.0);
        let _ = std::fs::remove_file(&cleanup.1);
    }
    result
}

/// Recorre el archivo una vez para crear el índice de líneas y medir el ancho.
fn index_script(
    path: &Path,
    offsets_path: &Path,
) -> Result<(u64, usize, usize, Option<String>), DbError> {
    let mut file = File::open(path)
        .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo abrir el script: {error}", error = error)))?;
    let bytes = file
        .metadata()
        .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo medir el script: {error}", error = error)))?
        .len();
    let mut offsets = BufWriter::new(File::create(offsets_path).map_err(|error| {
        DbError::SyncGen(crate::trf!("no se pudo crear el índice del script: {error}", error = error))
    })?);
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut position = 0u64;
    let mut line_start = 0u64;
    let mut lines = 0usize;
    let mut max_chars = 0usize;
    let mut small = Vec::new();
    let collect_small = bytes <= HIGHLIGHT_LIMIT;

    offsets
        .write_all(&0u64.to_le_bytes())
        .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo escribir el índice: {error}", error = error)))?;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo leer el script: {error}", error = error)))?;
        if read == 0 {
            break;
        }
        if collect_small {
            small.extend_from_slice(&buffer[..read]);
        }
        for (index, byte) in buffer[..read].iter().enumerate() {
            if *byte == b'\n' {
                let end = position + index as u64;
                let width = usize::try_from(end - line_start).unwrap_or(usize::MAX);
                max_chars = max_chars.max(width);
                line_start = end + 1;
                lines += 1;
                if line_start < bytes {
                    offsets
                        .write_all(&line_start.to_le_bytes())
                        .map_err(|error| {
                            DbError::SyncGen(crate::trf!("no se pudo escribir el índice: {error}", error = error))
                        })?;
                }
            }
        }
        position += read as u64;
    }
    if line_start < bytes {
        let width = usize::try_from(bytes - line_start).unwrap_or(usize::MAX);
        max_chars = max_chars.max(width);
        lines += 1;
    }
    offsets
        .flush()
        .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo vaciar el índice: {error}", error = error)))?;

    let small_text = if collect_small {
        Some(String::from_utf8_lossy(&small).into_owned())
    } else {
        None
    };
    Ok((bytes, lines, max_chars, small_text))
}

/// Copia `source` a `destination` de forma atómica, por bloques.
pub(super) fn copy_file_atomic(source: &Path, destination: &Path) -> Result<(), String> {
    let mut input = File::open(source)
        .map_err(|error| crate::trf!("No se pudo abrir {}: {error}", _0 = source.display(), error = error))?;
    crate::fsio::write_atomic_with(destination, false, |output| {
        std::io::copy(&mut input, output).map(|_| ())
    })
}
