//! Generación de scripts SQL de sincronización (DDL + DML).
//!
//! El módulo nunca ejecuta SQL: solo produce texto revisable por el usuario.
//! Todo el script se envuelve en una transacción (`BEGIN; ... COMMIT;`) y los
//! identificadores y literales se escapan según el dialecto **de destino**.
//!
//! Las sentencias DDL cubren `CREATE TABLE`, `ALTER TABLE ADD/DROP/MODIFY
//! COLUMN` y `CREATE/DROP INDEX`. SQLite no admite `MODIFY COLUMN`, así que los
//! cambios de tipo, nulabilidad, clave primaria o restricciones se resuelven
//! reconstruyendo la tabla. Las sentencias DML cubren `INSERT` (agrupado en
//! lotes), `UPDATE` (solo columnas modificadas) y `DELETE` (por clave).

mod ddl;
mod dml;
mod literals;

use std::io::Write;

use crate::db::diff::data_diff::{DataDiffPlan, DiffSide, RowDiff};
use crate::db::model::{DbEngine, SchemaMeta};
use crate::db::DbError;

use ddl::write_ddl;
pub use dml::DmlScriptBuilder;
pub(crate) use literals::{format_key, qualified, quote, render_literal};
/// Filas por lote de `INSERT` (la especificación pide 500).
pub const DEFAULT_INSERT_BATCH_SIZE: usize = 500;

/// Sentido de la sincronización.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncDirection {
    /// El esquema y los datos de la izquierda se aplican a la derecha.
    LeftToRight,
    /// El esquema y los datos de la derecha se aplican a la izquierda.
    RightToLeft,
}

impl SyncDirection {
    /// Lado que actúa como origen.
    pub fn source_side(self) -> DiffSide {
        match self {
            SyncDirection::LeftToRight => DiffSide::Left,
            SyncDirection::RightToLeft => DiffSide::Right,
        }
    }

    /// Lado que actúa como destino.
    pub fn target_side(self) -> DiffSide {
        match self {
            SyncDirection::LeftToRight => DiffSide::Right,
            SyncDirection::RightToLeft => DiffSide::Left,
        }
    }

    /// Etiqueta legible para la interfaz.
    pub fn label(self) -> &'static str {
        match self {
            SyncDirection::LeftToRight => "izquierda -> derecha",
            SyncDirection::RightToLeft => "derecha -> izquierda",
        }
    }
}

/// Opciones del generador de sincronización.
#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub direction: SyncDirection,
    /// Filas por `INSERT` múltiple.
    pub insert_batch_size: usize,
    /// Incluir DDL en [`generate_sync_script`].
    pub include_ddl: bool,
    /// Incluir DML en [`generate_sync_script`].
    pub include_dml: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            direction: SyncDirection::LeftToRight,
            insert_batch_size: DEFAULT_INSERT_BATCH_SIZE,
            include_ddl: true,
            include_dml: true,
        }
    }
}

impl SyncOptions {
    pub(super) fn sanitized(mut self) -> Self {
        if self.insert_batch_size == 0 {
            self.insert_batch_size = DEFAULT_INSERT_BATCH_SIZE;
        }
        self
    }
}

/// Script SQL generado, listo para mostrar, copiar o guardar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncScript {
    /// Texto SQL completo, incluido `BEGIN;`/`COMMIT;`.
    pub sql: String,
    /// Advertencias que el usuario debe revisar antes de ejecutar el script.
    pub warnings: Vec<String>,
    /// Número de sentencias (sin contar la transacción).
    pub statements: usize,
}

impl SyncScript {
    /// `true` si el script no contiene ninguna sentencia.
    pub fn is_empty(&self) -> bool {
        self.statements == 0
    }
}

/// Riesgo real de una operación DDL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum RiskLevel {
    /// Solo crea objetos o añade columnas opcionales.
    #[default]
    Safe,
    /// Puede perder datos o rendimiento, pero no elimina objetos por sí sola.
    PotentiallyDestructive,
    /// Elimina datos u objetos de forma directa.
    Destructive,
    /// El motor no permite generarla con seguridad: requiere intervención manual.
    Unsupported,
}

impl RiskLevel {
    pub fn label(self) -> &'static str {
        match self {
            RiskLevel::Safe => crate::i18n::tr("no destructiva"),
            RiskLevel::PotentiallyDestructive => crate::i18n::tr("potencialmente destructiva"),
            RiskLevel::Destructive => crate::i18n::tr("destructiva"),
            RiskLevel::Unsupported => crate::i18n::tr("no soportada automáticamente"),
        }
    }
}

/// Contadores de operaciones por nivel de riesgo.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RiskCounts {
    pub safe: usize,
    pub potentially_destructive: usize,
    pub destructive: usize,
    pub unsupported: usize,
}

impl RiskCounts {
    pub fn total(&self) -> usize {
        self.safe + self.potentially_destructive + self.destructive + self.unsupported
    }
}

/// Operación individual del plan DDL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdlOperation {
    pub sql: String,
    pub risk: RiskLevel,
    pub description: String,
}

impl DdlOperation {
    /// `true` si la operación modifica objetos existentes.
    pub fn is_unsupported(&self) -> bool {
        self.risk == RiskLevel::Unsupported
    }
}

/// Plan DDL completo con clasificación de riesgo.
///
/// El mismo plan produce el SQL que se muestra y el que se ejecuta: la vista
/// previa no se recalcula entre la confirmación y la aplicación.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DdlPlan {
    pub sql: String,
    pub warnings: Vec<String>,
    pub statements: usize,
    pub operations: Vec<DdlOperation>,
}

impl DdlPlan {
    pub fn is_empty(&self) -> bool {
        self.statements == 0
    }

    pub fn risk_counts(&self) -> RiskCounts {
        let mut counts = RiskCounts::default();
        for operation in &self.operations {
            match operation.risk {
                RiskLevel::Safe => counts.safe += 1,
                RiskLevel::PotentiallyDestructive => counts.potentially_destructive += 1,
                RiskLevel::Destructive => counts.destructive += 1,
                RiskLevel::Unsupported => counts.unsupported += 1,
            }
        }
        counts
    }

    pub fn has_destructive(&self) -> bool {
        self.operations
            .iter()
            .any(|operation| operation.risk == RiskLevel::Destructive)
    }

    /// Operaciones que el usuario debe revisar (destructivas o manuales).
    pub fn review_items(&self) -> Vec<&DdlOperation> {
        self.operations
            .iter()
            .filter(|operation| operation.risk >= RiskLevel::PotentiallyDestructive)
            .collect()
    }
}

/// Sumidero de sentencias SQL con advertencias y contador.
///
/// Permite generar el script en memoria ([`Body`]) o directamente en un
/// archivo ([`FileSink`]) sin acumular el texto completo.
pub trait ScriptSink {
    /// Añade una sentencia (se recorta y se le asegura el `;` final).
    fn statement(&mut self, sql: &str) -> Result<(), DbError>;
    /// Añade un comentario de una línea.
    fn comment(&mut self, text: &str) -> Result<(), DbError>;
    /// Registra una advertencia deduplicada.
    fn warn(&mut self, text: String);
    /// Advertencias acumuladas (para funciones que las generan in situ).
    fn warnings_mut(&mut self) -> &mut Vec<String>;
    /// Número de sentencias emitidas.
    fn statement_count(&self) -> usize;
    /// Advertencias acumuladas.
    fn warnings(&self) -> &[String];
    /// Fija el nivel de riesgo de las próximas sentencias (solo lo usan los
    /// generadores de planes; los sumideros de archivo lo ignoran).
    fn set_risk(&mut self, _risk: RiskLevel, _description: &str) {}
    /// Registra una operación que requiere intervención manual.
    fn manual(&mut self, _description: &str) {}
}

/// Acumulador en memoria de sentencias y advertencias.
#[derive(Debug, Default)]
pub(super) struct Body {
    pub(super) sql: String,
    pub(super) statements: usize,
    pub(super) warnings: Vec<String>,
}

impl ScriptSink for Body {
    fn statement(&mut self, sql: &str) -> Result<(), DbError> {
        let sql = sql.trim();
        if sql.is_empty() {
            return Ok(());
        }
        if self.statements > 0 && !self.sql.ends_with('\n') {
            self.sql.push('\n');
        }
        self.sql.push_str(sql);
        if !sql.ends_with(';') {
            self.sql.push(';');
        }
        self.sql.push('\n');
        self.statements += 1;
        Ok(())
    }

    fn comment(&mut self, text: &str) -> Result<(), DbError> {
        // Un salto de línea dentro de un comentario `--` convertiría el resto
        // en SQL ejecutable; se colapsa a espacio.
        let text = text
            .trim_end()
            .replace(['\n', '\r'], " ")
            .replace('\0', " ");
        if text.is_empty() {
            return Ok(());
        }
        if !self.sql.is_empty() && !self.sql.ends_with('\n') {
            self.sql.push('\n');
        }
        self.sql.push_str(&text);
        self.sql.push('\n');
        Ok(())
    }

    fn warn(&mut self, text: String) {
        if !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    fn warnings_mut(&mut self) -> &mut Vec<String> {
        &mut self.warnings
    }

    fn statement_count(&self) -> usize {
        self.statements
    }

    fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// Sumidero que acumula un [`DdlPlan`] con la clasificación de cada sentencia.
#[derive(Debug, Default)]
pub(super) struct DdlPlanSink {
    body: Body,
    operations: Vec<DdlOperation>,
    risk: RiskLevel,
    description: String,
}

impl DdlPlanSink {
    fn finish(self) -> DdlPlan {
        let body = self.body;
        let mut sql = String::from("BEGIN;\n");
        sql.push_str(&body.sql);
        sql.push_str("COMMIT;\n");
        DdlPlan {
            sql,
            warnings: body.warnings,
            statements: body.statements,
            operations: self.operations,
        }
    }
}

impl ScriptSink for DdlPlanSink {
    fn statement(&mut self, sql: &str) -> Result<(), DbError> {
        self.body.statement(sql)?;
        let sql = sql.trim();
        if sql.is_empty() {
            return Ok(());
        }
        let mut sql = sql.to_string();
        if !sql.ends_with(';') {
            sql.push(';');
        }
        self.operations.push(DdlOperation {
            sql,
            risk: self.risk,
            description: if self.description.is_empty() {
                crate::i18n::tr("operación DDL").to_string()
            } else {
                self.description.clone()
            },
        });
        Ok(())
    }

    fn comment(&mut self, text: &str) -> Result<(), DbError> {
        self.body.comment(text)
    }

    fn warn(&mut self, text: String) {
        self.body.warn(text);
    }

    fn warnings_mut(&mut self) -> &mut Vec<String> {
        self.body.warnings_mut()
    }

    fn statement_count(&self) -> usize {
        self.body.statement_count()
    }

    fn warnings(&self) -> &[String] {
        self.body.warnings()
    }

    fn set_risk(&mut self, risk: RiskLevel, description: &str) {
        self.risk = risk;
        self.description = description.to_string();
    }

    fn manual(&mut self, description: &str) {
        self.operations.push(DdlOperation {
            sql: String::new(),
            risk: RiskLevel::Unsupported,
            description: description.to_string(),
        });
    }
}

/// Sumidero que escribe el SQL directamente en un archivo o cualquier
/// [`Write`], sin acumular el script completo en memoria.
///
/// El llamador debe envolver el script con [`FileSink::begin`] y
/// [`FileSink::finish`] para incluir `BEGIN;`/`COMMIT;`.
pub struct FileSink<W: Write> {
    out: W,
    statements: usize,
    warnings: Vec<String>,
    at_line_start: bool,
    started: bool,
}

impl<W: Write> FileSink<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            statements: 0,
            warnings: Vec::new(),
            at_line_start: true,
            started: false,
        }
    }

    /// Escribe `BEGIN;` y marca el inicio de la transacción.
    pub fn begin(&mut self) -> Result<(), DbError> {
        if self.started {
            return Ok(());
        }
        self.started = true;
        self.raw("BEGIN;\n")
    }

    /// Escribe `COMMIT;` y vacía el búfer del escritor.
    pub fn finish(&mut self) -> Result<(), DbError> {
        self.begin()?;
        self.raw("COMMIT;\n")?;
        self.out
            .flush()
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo vaciar el script: {error}", error = error)))
    }

    /// Acceso al escritor subyacente (por ejemplo, para `sync_all`).
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.out
    }

    pub fn into_inner(self) -> W {
        self.out
    }

    fn raw(&mut self, text: &str) -> Result<(), DbError> {
        self.out
            .write_all(text.as_bytes())
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo escribir el script: {error}", error = error)))?;
        self.at_line_start = text.ends_with('\n');
        Ok(())
    }

    fn ensure_line_start(&mut self) -> Result<(), DbError> {
        if !self.at_line_start {
            self.raw("\n")?;
        }
        Ok(())
    }
}

impl<W: Write> ScriptSink for FileSink<W> {
    fn statement(&mut self, sql: &str) -> Result<(), DbError> {
        let sql = sql.trim();
        if sql.is_empty() {
            return Ok(());
        }
        if self.statements > 0 {
            self.ensure_line_start()?;
        }
        self.out
            .write_all(sql.as_bytes())
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo escribir el script: {error}", error = error)))?;
        if !sql.ends_with(';') {
            self.out.write_all(b";").map_err(|error| {
                DbError::SyncGen(crate::trf!("no se pudo escribir el script: {error}", error = error))
            })?;
        }
        self.out
            .write_all(b"\n")
            .map_err(|error| DbError::SyncGen(crate::trf!("no se pudo escribir el script: {error}", error = error)))?;
        self.at_line_start = true;
        self.statements += 1;
        Ok(())
    }

    fn comment(&mut self, text: &str) -> Result<(), DbError> {
        let text = text
            .trim_end()
            .replace(['\n', '\r'], " ")
            .replace('\0', " ");
        if text.is_empty() {
            return Ok(());
        }
        self.ensure_line_start()?;
        self.raw(&text)?;
        self.raw("\n")
    }

    fn warn(&mut self, text: String) {
        if !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    fn warnings_mut(&mut self) -> &mut Vec<String> {
        &mut self.warnings
    }

    fn statement_count(&self) -> usize {
        self.statements
    }

    fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

pub(super) fn finish_script(body: Body) -> SyncScript {
    let mut sql = String::from("BEGIN;\n");
    sql.push_str(&body.sql);
    sql.push_str("COMMIT;\n");
    SyncScript {
        sql,
        warnings: body.warnings,
        statements: body.statements,
    }
}

/// Construye el plan DDL con orden de dependencias y clasificación de riesgo.
///
/// El dialecto se toma de `target.engine`. No se ejecuta nada.
pub fn plan_ddl(source: &SchemaMeta, target: &SchemaMeta) -> Result<DdlPlan, DbError> {
    let mut sink = DdlPlanSink::default();
    write_ddl(source, target, &mut sink)?;
    Ok(sink.finish())
}

/// Genera el DDL necesario para convertir `target` en `source`.
///
/// El dialecto se toma de `target.engine`. No se ejecuta nada.
pub fn generate_ddl_script(
    source: &SchemaMeta,
    target: &SchemaMeta,
    _options: &SyncOptions,
) -> Result<SyncScript, DbError> {
    let plan = plan_ddl(source, target)?;
    Ok(SyncScript {
        sql: plan.sql,
        warnings: plan.warnings,
        statements: plan.statements,
    })
}

/// Genera el DML necesario para aplicar las diferencias al lado de destino.
pub fn generate_dml_script(
    plan: &DataDiffPlan,
    diffs: &[RowDiff],
    engine: DbEngine,
    options: &SyncOptions,
) -> Result<SyncScript, DbError> {
    let options = options.clone().sanitized();
    let mut body = Body::default();
    {
        let mut builder = DmlScriptBuilder::new(plan, engine, &options, &mut body);
        builder.write_header()?;
        for diff in diffs {
            builder.push(diff)?;
        }
        builder.finish()?;
    }
    Ok(finish_script(body))
}

/// Escribe el DDL de sincronización directamente en `sink`.
pub fn write_ddl_script(
    source: &SchemaMeta,
    target: &SchemaMeta,
    sink: &mut dyn ScriptSink,
) -> Result<(), DbError> {
    write_ddl(source, target, sink)
}

/// Genera un script único con DDL y DML en la misma transacción.
pub fn generate_sync_script(
    left: &SchemaMeta,
    right: &SchemaMeta,
    plan: &DataDiffPlan,
    diffs: &[RowDiff],
    options: &SyncOptions,
) -> Result<SyncScript, DbError> {
    let options = options.clone().sanitized();
    let (source, target) = match options.direction {
        SyncDirection::LeftToRight => (left, right),
        SyncDirection::RightToLeft => (right, left),
    };

    let mut body = Body::default();
    if options.include_ddl {
        write_ddl(source, target, &mut body)?;
    }
    if options.include_dml {
        let mut builder = DmlScriptBuilder::new(plan, target.engine, &options, &mut body);
        builder.write_header()?;
        for diff in diffs {
            builder.push(diff)?;
        }
        builder.finish()?;
    }
    Ok(finish_script(body))
}

#[cfg(test)]
mod tests {
    mod common;
    mod ddl;
    mod dml;
}
