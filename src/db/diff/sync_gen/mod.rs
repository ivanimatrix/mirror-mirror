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

/// Acumulador interno de sentencias y advertencias.
#[derive(Debug, Default)]
pub(super) struct Body {
    pub(super) sql: String,
    pub(super) statements: usize,
    pub(super) warnings: Vec<String>,
}

impl Body {
    pub(super) fn statement(&mut self, sql: impl AsRef<str>) {
        let sql = sql.as_ref().trim();
        if sql.is_empty() {
            return;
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
    }

    pub(super) fn comment(&mut self, text: &str) {
        // Un salto de línea dentro de un comentario `--` convertiría el resto
        // en SQL ejecutable; se colapsa a espacio.
        let text = text
            .trim_end()
            .replace(['\n', '\r'], " ")
            .replace('\0', " ");
        if text.is_empty() {
            return;
        }
        if !self.sql.is_empty() && !self.sql.ends_with('\n') {
            self.sql.push('\n');
        }
        self.sql.push_str(&text);
        self.sql.push('\n');
    }

    pub(super) fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    pub(super) fn append(&mut self, mut other: Body) {
        if !other.sql.is_empty() {
            if !self.sql.is_empty() && !self.sql.ends_with('\n') {
                self.sql.push('\n');
            }
            self.sql.push_str(&other.sql);
        }
        self.statements += other.statements;
        for warning in other.warnings.drain(..) {
            self.warn(warning);
        }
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

/// Genera el DDL necesario para convertir `target` en `source`.
///
/// El dialecto se toma de `target.engine`. No se ejecuta nada.
pub fn generate_ddl_script(
    source: &SchemaMeta,
    target: &SchemaMeta,
    _options: &SyncOptions,
) -> Result<SyncScript, DbError> {
    let mut body = Body::default();
    write_ddl(source, target, &mut body)?;
    Ok(finish_script(body))
}

/// Genera el DML necesario para aplicar las diferencias al lado de destino.
pub fn generate_dml_script(
    plan: &DataDiffPlan,
    diffs: &[RowDiff],
    engine: DbEngine,
    options: &SyncOptions,
) -> Result<SyncScript, DbError> {
    let options = options.clone().sanitized();
    let mut builder = DmlScriptBuilder::new(plan, engine, &options);
    for diff in diffs {
        builder.push(diff)?;
    }
    builder.finish()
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
        let mut builder = DmlScriptBuilder::new(plan, target.engine, &options);
        for diff in diffs {
            builder.push(diff)?;
        }
        body.append(builder.finish_body()?);
    }
    Ok(finish_script(body))
}

#[cfg(test)]
mod tests {
    mod common;
    mod ddl;
    mod dml;
}
