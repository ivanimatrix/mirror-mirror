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

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

use crate::db::diff::data_diff::{
    DataDiffPlan, DiffColumn, DiffSide, KeyColumn, RowDiff, StreamRow,
};
use crate::db::model::{
    normalize_sql, quote_ident, CanonicalType, CanonicalValue, Column, Constraint, DbEngine, Index,
    SchemaMeta, Table, TableKind,
};
use crate::db::DbError;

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
    fn sanitized(mut self) -> Self {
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
struct Body {
    sql: String,
    statements: usize,
    warnings: Vec<String>,
}

impl Body {
    fn statement(&mut self, sql: impl AsRef<str>) {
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

    fn comment(&mut self, text: &str) {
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

    fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    fn append(&mut self, mut other: Body) {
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

fn finish_script(body: Body) -> SyncScript {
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

/// Generador incremental de DML, útil para consumir los lotes del data diff sin
/// acumular todas las filas en memoria.
pub struct DmlScriptBuilder<'a> {
    plan: &'a DataDiffPlan,
    engine: DbEngine,
    direction: SyncDirection,
    batch_size: usize,
    pending_columns: Vec<String>,
    pending_rows: Vec<String>,
    body: Body,
}

impl<'a> DmlScriptBuilder<'a> {
    pub fn new(plan: &'a DataDiffPlan, engine: DbEngine, options: &SyncOptions) -> Self {
        let options = options.clone().sanitized();
        let mut body = Body::default();
        if !plan.excluded_left.is_empty() {
            body.comment(&format!(
                "-- Columnas excluidas (solo izquierda): {}",
                plan.excluded_left.join(", ")
            ));
        }
        if !plan.excluded_right.is_empty() {
            body.comment(&format!(
                "-- Columnas excluidas (solo derecha): {}",
                plan.excluded_right.join(", ")
            ));
        }
        Self {
            plan,
            engine,
            direction: options.direction,
            batch_size: options.insert_batch_size,
            pending_columns: Vec::new(),
            pending_rows: Vec::new(),
            body,
        }
    }

    /// Añade una diferencia de fila.
    pub fn push(&mut self, diff: &RowDiff) -> Result<(), DbError> {
        match (self.direction, diff) {
            (SyncDirection::LeftToRight, RowDiff::LeftOnly(row)) => {
                self.push_insert(row, DiffSide::Left)
            }
            (SyncDirection::LeftToRight, RowDiff::RightOnly(row)) => {
                self.push_delete(row, DiffSide::Right)
            }
            (
                SyncDirection::LeftToRight,
                RowDiff::Modified {
                    pk,
                    left,
                    diff_cols,
                    ..
                },
            ) => self.push_update(pk, left, diff_cols, DiffSide::Left, DiffSide::Right),
            (SyncDirection::RightToLeft, RowDiff::RightOnly(row)) => {
                self.push_insert(row, DiffSide::Right)
            }
            (SyncDirection::RightToLeft, RowDiff::LeftOnly(row)) => {
                self.push_delete(row, DiffSide::Left)
            }
            (
                SyncDirection::RightToLeft,
                RowDiff::Modified {
                    pk,
                    right,
                    diff_cols,
                    ..
                },
            ) => self.push_update(pk, right, diff_cols, DiffSide::Right, DiffSide::Left),
        }
    }

    /// Cierra el generador y devuelve el script DML completo.
    pub fn finish(self) -> Result<SyncScript, DbError> {
        Ok(finish_script(self.finish_body()?))
    }

    fn finish_body(mut self) -> Result<Body, DbError> {
        self.flush_inserts();
        Ok(self.body)
    }

    fn target_table(&self) -> String {
        let side = self.direction.target_side();
        qualified(self.engine, self.plan.schema(side), self.plan.table(side))
    }

    fn push_insert(&mut self, row: &StreamRow, source_side: DiffSide) -> Result<(), DbError> {
        let plan = self.plan;
        let mut columns = Vec::new();
        let mut literals = Vec::new();
        let mut omitted = Vec::new();

        for (index, column) in plan.columns.iter().enumerate() {
            let value = row.values.get(index).ok_or_else(|| {
                DbError::SyncGen(format!(
                    "la fila no contiene el valor de la columna '{}'",
                    column.name
                ))
            })?;
            if matches!(value, CanonicalValue::LargeBlob { .. }) {
                omitted.push(column.name.clone());
                continue;
            }
            let data_type = side_type(column, source_side);
            let literal = render_literal(self.engine, data_type, value, &mut self.body.warnings)?;
            columns.push(quote(self.engine, &column.name));
            literals.push(literal);
        }

        if !omitted.is_empty() {
            let key = format_key(&row.pk);
            for column in &omitted {
                self.body.comment(&format!(
                    "-- OMITIDO: BLOB > 64KB en pk={key} (columna {column})"
                ));
            }
            self.body.warn(format!(
                "Se omitieron columnas BLOB grandes en la fila con pk={key}; revisa el script."
            ));
        }

        if columns.is_empty() {
            self.body.comment(&format!(
                "-- OMITIDO: fila sin columnas insertables en pk={}",
                format_key(&row.pk)
            ));
            return Ok(());
        }

        if columns != self.pending_columns {
            self.flush_inserts();
            self.pending_columns = columns;
        }
        self.pending_rows.push(format!("({})", literals.join(", ")));
        if self.pending_rows.len() >= self.batch_size {
            self.flush_inserts();
        }
        Ok(())
    }

    fn push_delete(&mut self, row: &StreamRow, target_side: DiffSide) -> Result<(), DbError> {
        self.flush_inserts();
        let plan = self.plan;
        let target = self.target_table();
        let predicate = where_clause(
            self.engine,
            &plan.key,
            &row.pk,
            target_side,
            &mut self.body.warnings,
        )?;
        self.body
            .statement(format!("DELETE FROM {target} WHERE {predicate};"));
        Ok(())
    }

    fn push_update(
        &mut self,
        pk: &[CanonicalValue],
        source_row: &StreamRow,
        diff_cols: &[u16],
        source_side: DiffSide,
        target_side: DiffSide,
    ) -> Result<(), DbError> {
        self.flush_inserts();
        let plan = self.plan;
        let mut assignments = Vec::new();

        for &index in diff_cols {
            let index = usize::from(index);
            let column = plan.columns.get(index).ok_or_else(|| {
                DbError::SyncGen(format!(
                    "la columna con índice {index} no existe en el plan"
                ))
            })?;
            let value = source_row.values.get(index).ok_or_else(|| {
                DbError::SyncGen(format!(
                    "la fila no contiene el valor de la columna '{}'",
                    column.name
                ))
            })?;
            if matches!(value, CanonicalValue::LargeBlob { .. }) {
                self.body.comment(&format!(
                    "-- OMITIDO: BLOB > 64KB en pk={} (columna {})",
                    format_key(pk),
                    column.name
                ));
                self.body.warn(format!(
                    "Se omitió la actualización de la columna BLOB grande '{}'.",
                    column.name
                ));
                continue;
            }
            let data_type = side_type(column, source_side);
            let literal = render_literal(self.engine, data_type, value, &mut self.body.warnings)?;
            assignments.push(format!("{} = {literal}", quote(self.engine, &column.name)));
        }

        if assignments.is_empty() {
            return Ok(());
        }

        let target = self.target_table();
        let predicate = where_clause(
            self.engine,
            &plan.key,
            pk,
            target_side,
            &mut self.body.warnings,
        )?;
        self.body.statement(format!(
            "UPDATE {target} SET {} WHERE {predicate};",
            assignments.join(", ")
        ));
        Ok(())
    }

    fn flush_inserts(&mut self) {
        if self.pending_rows.is_empty() {
            return;
        }
        let target = self.target_table();
        let columns = self.pending_columns.join(", ");
        let values = self.pending_rows.join(",\n    ");
        self.body.statement(format!(
            "INSERT INTO {target} ({columns}) VALUES\n    {values};"
        ));
        self.pending_rows.clear();
    }
}

fn side_type(column: &DiffColumn, side: DiffSide) -> &CanonicalType {
    match side {
        DiffSide::Left => &column.left_type,
        DiffSide::Right => &column.right_type,
    }
}

fn where_clause(
    engine: DbEngine,
    key: &[KeyColumn],
    pk: &[CanonicalValue],
    target_side: DiffSide,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    if key.len() != pk.len() {
        return Err(DbError::SyncGen(format!(
            "la clave de la fila tiene {} valores pero el plan espera {}",
            pk.len(),
            key.len()
        )));
    }
    let mut parts = Vec::with_capacity(key.len());
    for (key_column, value) in key.iter().zip(pk) {
        if matches!(value, CanonicalValue::LargeBlob { .. }) {
            return Err(DbError::SyncGen(format!(
                "la clave '{}' no puede ser un BLOB grande",
                key_column.name
            )));
        }
        let data_type = match target_side {
            DiffSide::Left => &key_column.left_type,
            DiffSide::Right => &key_column.right_type,
        };
        let literal = render_literal(engine, data_type, value, warnings)?;
        let column = quote(engine, &key_column.name);
        // El data diff ordena las claves de texto en binario; la comparación
        // del WHERE debe usar la misma collation para no afectar varias filas.
        let left = if is_text_key(data_type) {
            match engine {
                DbEngine::Postgres => format!("{column} COLLATE \"C\""),
                DbEngine::MySql => format!("BINARY {column}"),
                DbEngine::Sqlite => format!("{column} COLLATE BINARY"),
            }
        } else {
            column
        };
        parts.push(format!("{left} = {literal}"));
    }
    Ok(parts.join(" AND "))
}

fn is_text_key(data_type: &CanonicalType) -> bool {
    matches!(data_type, CanonicalType::Varchar(_) | CanonicalType::Text)
}

fn write_ddl(source: &SchemaMeta, target: &SchemaMeta, body: &mut Body) -> Result<(), DbError> {
    let engine = target.engine;

    // Tablas que solo existen en el destino: se eliminan (en orden inverso
    // para reducir problemas de dependencias).
    let only_target = target
        .tables
        .keys()
        .filter(|name| !source.tables.contains_key(*name))
        .collect::<Vec<_>>();
    for name in only_target.iter().rev() {
        let Some(table) = target.tables.get(*name) else {
            continue;
        };
        if table.kind == TableKind::View {
            body.warn(format!(
                "La vista '{}' solo existe en el destino; no se elimina automáticamente.",
                table.name
            ));
            continue;
        }
        body.comment(&format!(
            "-- La tabla '{}' solo existe en el destino y se elimina.",
            table.name
        ));
        body.warn(format!(
            "Se eliminará la tabla '{}' del destino; revisa que no contenga datos necesarios.",
            table.name
        ));
        body.statement(format!(
            "DROP TABLE IF EXISTS {};",
            qualified(engine, &target.schema, &table.name)
        ));
    }

    // Tablas que solo existen en el origen: se crean.
    for table in source.tables.values() {
        if target.tables.contains_key(&table.name) {
            continue;
        }
        if table.kind == TableKind::View {
            body.warn(format!(
                "La vista '{}' no se crea automáticamente; añádela manualmente.",
                table.name
            ));
            continue;
        }
        body.comment(&format!(
            "-- La tabla '{}' solo existe en el origen y se crea.",
            table.name
        ));
        let create_sql = create_table_sql(
            engine,
            &target.schema,
            &table.name,
            table,
            source.engine,
            &mut body.warnings,
        )?;
        body.statement(create_sql);
        for index in table.indexes.values() {
            if let Some(sql) = create_index_sql(engine, &target.schema, &table.name, index, body) {
                body.statement(sql);
            }
        }
    }

    // Tablas presentes en ambos lados: se alteran.
    for source_table in source.tables.values() {
        let Some(target_table) = target.tables.get(&source_table.name) else {
            continue;
        };
        if source_table.kind == TableKind::View || target_table.kind == TableKind::View {
            if source_table.definition != target_table.definition {
                body.warn(format!(
                    "La vista '{}' difiere entre los lados; actualízala manualmente.",
                    source_table.name
                ));
            }
            continue;
        }
        alter_table_sql(
            engine,
            &target.schema,
            source.engine,
            source_table,
            target_table,
            body,
        )?;
    }

    Ok(())
}

fn alter_table_sql(
    engine: DbEngine,
    target_schema: &str,
    source_engine: DbEngine,
    source: &Table,
    target: &Table,
    body: &mut Body,
) -> Result<(), DbError> {
    let source_columns = sorted_columns(source);
    let target_names = target
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect::<Vec<_>>();

    let added = source_columns
        .iter()
        .copied()
        .filter(|column| !target_names.contains(&column.name.as_str()))
        .collect::<Vec<_>>();
    let removed_names = target
        .columns
        .iter()
        .filter(|column| !source.columns.iter().any(|c| c.name == column.name))
        .map(|column| column.name.as_str())
        .collect::<BTreeSet<_>>();
    let removed = target
        .columns
        .iter()
        .filter(|column| removed_names.contains(column.name.as_str()))
        .collect::<Vec<_>>();
    let modified = source_columns
        .iter()
        .copied()
        .filter_map(|source_column| {
            let target_column = target
                .columns
                .iter()
                .find(|c| c.name == source_column.name)?;
            column_changed(source_column, target_column).then_some((source_column, target_column))
        })
        .collect::<Vec<_>>();

    let primary_key_changed = primary_key_columns(source)
        .iter()
        .map(|column| column.name.as_str())
        .ne(primary_key_columns(target)
            .iter()
            .map(|column| column.name.as_str()));
    let constraints_changed = source.constraints != target.constraints;
    let removed_column_indexed = target.indexes.values().any(|index| {
        index
            .columns
            .iter()
            .any(|column| removed_names.contains(column.as_str()))
    });

    if engine == DbEngine::Sqlite
        && (!modified.is_empty()
            || primary_key_changed
            || constraints_changed
            || removed_column_indexed)
    {
        rebuild_sqlite_table(target_schema, source_engine, source, target, body)?;
        return Ok(());
    }

    let target_table = qualified(engine, target_schema, &source.name);

    // En PostgreSQL y MySQL hay que soltar los índices que usan una columna
    // eliminada antes de borrarla. En SQLite ese caso fuerza una reconstrucción.
    let mut dropped_indexes = BTreeSet::new();
    for (name, index) in &target.indexes {
        let uses_removed = index
            .columns
            .iter()
            .any(|column| removed_names.contains(column.as_str()));
        if uses_removed {
            body.statement(drop_index_sql(engine, target_schema, &source.name, index));
            dropped_indexes.insert(name.clone());
        }
    }

    for column in removed {
        body.statement(format!(
            "ALTER TABLE {target_table} DROP COLUMN {};",
            quote(engine, &column.name)
        ));
    }

    for column in &added {
        if !column.nullable && column.default.is_none() {
            body.warn(format!(
                "La columna '{}' es NOT NULL y no tiene DEFAULT; añadirla a una tabla con datos puede fallar.",
                column.name
            ));
        }
        let definition = column_definition(engine, column, source_engine, &mut body.warnings);
        body.statement(format!(
            "ALTER TABLE {target_table} ADD COLUMN {definition};"
        ));
    }

    for (source_column, target_column) in &modified {
        for statement in modify_column_sqls(
            engine,
            &target_table,
            source_engine,
            source_column,
            target_column,
            &mut body.warnings,
        ) {
            body.statement(statement);
        }
    }

    if primary_key_changed {
        body.warn(format!(
            "La clave primaria de '{}' cambió; ajústala manualmente en el destino.",
            source.name
        ));
    }
    if constraints_changed {
        body.warn(format!(
            "Las restricciones de clave foránea de '{}' cambiaron; revísalas manualmente.",
            source.name
        ));
    }

    let remaining_target_indexes = target
        .indexes
        .iter()
        .filter(|(name, _)| !dropped_indexes.contains(*name))
        .map(|(name, index)| (name.clone(), index.clone()))
        .collect::<BTreeMap<_, _>>();

    sync_indexes(
        engine,
        target_schema,
        &source.name,
        &source.indexes,
        &remaining_target_indexes,
        body,
    );

    Ok(())
}

fn modify_column_sqls(
    engine: DbEngine,
    target_table: &str,
    source_engine: DbEngine,
    source: &Column,
    target: &Column,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    match engine {
        DbEngine::MySql => vec![format!(
            "ALTER TABLE {target_table} MODIFY COLUMN {};",
            column_definition(engine, source, source_engine, warnings)
        )],
        DbEngine::Postgres => {
            let mut statements = Vec::new();
            let column = quote(engine, &source.name);
            if source.data_type != target.data_type {
                statements.push(format!(
                    "ALTER TABLE {target_table} ALTER COLUMN {column} TYPE {};",
                    sql_type(engine, &source.data_type)
                ));
            }
            if source.nullable != target.nullable {
                let action = if source.nullable {
                    "DROP NOT NULL"
                } else {
                    "SET NOT NULL"
                };
                statements.push(format!(
                    "ALTER TABLE {target_table} ALTER COLUMN {column} {action};"
                ));
            }
            if normalized_default(source) != normalized_default(target) {
                if source_engine == engine {
                    match &source.default {
                        Some(default) => statements.push(format!(
                            "ALTER TABLE {target_table} ALTER COLUMN {column} SET DEFAULT {};",
                            normalize_sql(default)
                        )),
                        None => statements.push(format!(
                            "ALTER TABLE {target_table} ALTER COLUMN {column} DROP DEFAULT;"
                        )),
                    }
                } else {
                    warnings.push(format!(
                        "Se omitió el cambio de DEFAULT de la columna '{}': proviene de {} y el destino es {}.",
                        source.name,
                        source_engine.name(),
                        engine.name()
                    ));
                }
            }
            statements
        }
        DbEngine::Sqlite => Vec::new(),
    }
}

fn rebuild_sqlite_table(
    schema: &str,
    source_engine: DbEngine,
    source: &Table,
    target: &Table,
    body: &mut Body,
) -> Result<(), DbError> {
    let temp_name = format!("{}__sync_new", source.name);
    body.comment(&format!(
        "-- Reconstrucción de '{}': SQLite no admite MODIFY COLUMN.",
        source.name
    ));
    body.warn(format!(
        "La tabla '{}' se reconstruye para aplicar cambios de tipo, clave primaria o restricciones.",
        source.name
    ));

    let create_sql = create_table_sql(
        DbEngine::Sqlite,
        schema,
        &temp_name,
        source,
        source_engine,
        &mut body.warnings,
    )?;
    body.statement(create_sql);

    let common = sorted_columns(source)
        .into_iter()
        .filter(|column| target.columns.iter().any(|c| c.name == column.name))
        .collect::<Vec<_>>();
    if common.is_empty() {
        body.warn(format!(
            "La tabla '{}' no tiene columnas en común con el destino; no se copiarán datos.",
            source.name
        ));
    } else {
        let columns = common
            .iter()
            .map(|column| quote(DbEngine::Sqlite, &column.name))
            .collect::<Vec<_>>()
            .join(", ");
        body.statement(format!(
            "INSERT INTO {} ({columns}) SELECT {columns} FROM {};",
            qualified(DbEngine::Sqlite, schema, &temp_name),
            qualified(DbEngine::Sqlite, schema, &source.name)
        ));
    }

    body.statement(format!(
        "DROP TABLE {};",
        qualified(DbEngine::Sqlite, schema, &source.name)
    ));
    body.statement(format!(
        "ALTER TABLE {} RENAME TO {};",
        quote(DbEngine::Sqlite, &temp_name),
        quote(DbEngine::Sqlite, &source.name)
    ));

    for index in source.indexes.values() {
        if let Some(sql) = create_index_sql(DbEngine::Sqlite, schema, &source.name, index, body) {
            body.statement(sql);
        }
    }

    Ok(())
}

fn sync_indexes(
    engine: DbEngine,
    schema: &str,
    table: &str,
    source: &BTreeMap<String, Index>,
    target: &BTreeMap<String, Index>,
    body: &mut Body,
) {
    for (name, target_index) in target {
        let unchanged = source
            .get(name)
            .is_some_and(|source_index| source_index == target_index);
        if !unchanged {
            body.statement(drop_index_sql(engine, schema, table, target_index));
        }
    }
    for (name, source_index) in source {
        let unchanged = target
            .get(name)
            .is_some_and(|target_index| target_index == source_index);
        if !unchanged {
            if let Some(sql) = create_index_sql(engine, schema, table, source_index, body) {
                body.statement(sql);
            }
        }
    }
}

fn create_table_sql(
    engine: DbEngine,
    schema: &str,
    name: &str,
    table: &Table,
    source_engine: DbEngine,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    if table.kind == TableKind::View {
        return Err(DbError::SyncGen(format!(
            "no se puede generar un CREATE TABLE para la vista '{}'",
            table.name
        )));
    }

    let mut lines = Vec::new();
    for column in sorted_columns(table) {
        lines.push(format!(
            "    {}",
            column_definition(engine, column, source_engine, warnings)
        ));
    }

    let primary_key = primary_key_columns(table);
    if !primary_key.is_empty() {
        let columns = primary_key
            .iter()
            .map(|column| quote(engine, &column.name))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("    PRIMARY KEY ({columns})"));
    }

    for constraint in table.constraints.values() {
        lines.push(format!("    {}", constraint_sql(engine, constraint)));
    }

    if lines.is_empty() {
        return Err(DbError::SyncGen(format!(
            "la tabla '{}' no tiene columnas",
            table.name
        )));
    }

    Ok(format!(
        "CREATE TABLE {} (\n{}\n);",
        qualified(engine, schema, name),
        lines.join(",\n")
    ))
}

fn column_definition(
    engine: DbEngine,
    column: &Column,
    source_engine: DbEngine,
    warnings: &mut Vec<String>,
) -> String {
    let mut definition = format!(
        "{} {}",
        quote(engine, &column.name),
        sql_type(engine, &column.data_type)
    );
    if !column.nullable {
        definition.push_str(" NOT NULL");
    }
    if let Some(default) = &column.default {
        if source_engine == engine {
            definition.push_str(" DEFAULT ");
            definition.push_str(&normalize_sql(default));
        } else {
            warnings.push(format!(
                "Se omitió el DEFAULT de la columna '{}': proviene de {} y el destino es {}.",
                column.name,
                source_engine.name(),
                engine.name()
            ));
        }
    }
    definition
}

fn constraint_sql(engine: DbEngine, constraint: &Constraint) -> String {
    let columns = constraint
        .columns
        .iter()
        .map(|column| quote(engine, column))
        .collect::<Vec<_>>()
        .join(", ");
    let mut sql = format!(
        "CONSTRAINT {} FOREIGN KEY ({columns}) REFERENCES {}",
        quote(engine, &constraint.name),
        quote(engine, &constraint.referenced_table)
    );
    if !constraint.referenced_columns.is_empty() {
        let referenced = constraint
            .referenced_columns
            .iter()
            .map(|column| quote(engine, column))
            .collect::<Vec<_>>()
            .join(", ");
        sql.push_str(&format!(" ({referenced})"));
    }
    if let Some(action) = &constraint.on_delete {
        if !action.eq_ignore_ascii_case("NO ACTION") {
            sql.push_str(" ON DELETE ");
            sql.push_str(&normalize_sql(action));
        }
    }
    if let Some(action) = &constraint.on_update {
        if !action.eq_ignore_ascii_case("NO ACTION") {
            sql.push_str(" ON UPDATE ");
            sql.push_str(&normalize_sql(action));
        }
    }
    sql
}

fn create_index_sql(
    engine: DbEngine,
    schema: &str,
    table: &str,
    index: &Index,
    body: &mut Body,
) -> Option<String> {
    if index.partial {
        body.warn(format!(
            "El índice parcial '{}' de '{}' no se puede recrear: falta la expresión WHERE.",
            index.name, table
        ));
        return None;
    }
    if index.columns.is_empty() {
        body.warn(format!(
            "El índice '{}' de '{}' no tiene columnas y se omite.",
            index.name, table
        ));
        return None;
    }
    let unique = if index.unique { "UNIQUE " } else { "" };
    let columns = index
        .columns
        .iter()
        .map(|column| quote(engine, column))
        .collect::<Vec<_>>()
        .join(", ");
    // SQLite no acepta `ON esquema.tabla` en CREATE INDEX: el esquema, si
    // procede, se aplica al nombre del índice y la tabla va sin cualificar.
    let (index_name, table_name) = match engine {
        DbEngine::Sqlite => {
            let index_name = if schema.trim().is_empty() || schema == "main" {
                quote(engine, &index.name)
            } else {
                format!("{}.{}", quote(engine, schema), quote(engine, &index.name))
            };
            (index_name, quote(engine, table))
        }
        DbEngine::Postgres | DbEngine::MySql => {
            (quote(engine, &index.name), qualified(engine, schema, table))
        }
    };
    Some(format!(
        "CREATE {unique}INDEX {index_name} ON {table_name} ({columns});"
    ))
}

fn drop_index_sql(engine: DbEngine, schema: &str, table: &str, index: &Index) -> String {
    match engine {
        DbEngine::MySql => format!(
            "DROP INDEX {} ON {};",
            quote(engine, &index.name),
            qualified(engine, schema, table)
        ),
        DbEngine::Postgres => {
            if schema.trim().is_empty() {
                format!("DROP INDEX IF EXISTS {};", quote(engine, &index.name))
            } else {
                format!(
                    "DROP INDEX IF EXISTS {}.{};",
                    quote(engine, schema),
                    quote(engine, &index.name)
                )
            }
        }
        DbEngine::Sqlite => {
            let name = if schema.trim().is_empty() || schema == "main" {
                quote(engine, &index.name)
            } else {
                format!("{}.{}", quote(engine, schema), quote(engine, &index.name))
            };
            format!("DROP INDEX IF EXISTS {name};")
        }
    }
}

fn sorted_columns(table: &Table) -> Vec<&Column> {
    let mut columns = table.columns.iter().collect::<Vec<_>>();
    columns.sort_by_key(|column| column.ordinal);
    columns
}

fn primary_key_columns(table: &Table) -> Vec<&Column> {
    let mut columns = table
        .columns
        .iter()
        .filter(|column| column.is_primary_key())
        .collect::<Vec<_>>();
    columns.sort_by_key(|column| column.primary_key_position);
    columns
}

fn column_changed(source: &Column, target: &Column) -> bool {
    source.data_type != target.data_type
        || source.nullable != target.nullable
        || normalized_default(source) != normalized_default(target)
}

fn normalized_default(column: &Column) -> Option<String> {
    column.default.as_deref().map(normalize_sql)
}

fn quote(engine: DbEngine, name: &str) -> String {
    match engine {
        DbEngine::MySql => format!("`{}`", name.replace('`', "``")),
        DbEngine::Postgres | DbEngine::Sqlite => quote_ident(name),
    }
}

fn qualified(engine: DbEngine, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() {
        quote(engine, table)
    } else {
        format!("{}.{}", quote(engine, schema), quote(engine, table))
    }
}

fn sql_type(engine: DbEngine, data_type: &CanonicalType) -> String {
    match engine {
        DbEngine::Postgres => match data_type {
            CanonicalType::Int8 | CanonicalType::Int16 => "SMALLINT".to_string(),
            CanonicalType::Int32 => "INTEGER".to_string(),
            CanonicalType::Int64 => "BIGINT".to_string(),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: Some(scale),
            } => format!("NUMERIC({precision},{scale})"),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: None,
            } => format!("NUMERIC({precision})"),
            CanonicalType::Decimal { .. } => "NUMERIC".to_string(),
            CanonicalType::Float32 => "REAL".to_string(),
            CanonicalType::Float64 => "DOUBLE PRECISION".to_string(),
            CanonicalType::Boolean => "BOOLEAN".to_string(),
            CanonicalType::Varchar(Some(length)) => format!("VARCHAR({length})"),
            CanonicalType::Varchar(None) => "VARCHAR".to_string(),
            CanonicalType::Text => "TEXT".to_string(),
            CanonicalType::Blob => "BYTEA".to_string(),
            CanonicalType::Date => "DATE".to_string(),
            CanonicalType::Time => "TIME".to_string(),
            CanonicalType::TimestampUtc => "TIMESTAMPTZ".to_string(),
            CanonicalType::Json => "JSONB".to_string(),
            CanonicalType::Uuid => "UUID".to_string(),
            CanonicalType::Unknown(raw) => raw.clone(),
        },
        DbEngine::MySql => match data_type {
            CanonicalType::Int8 => "TINYINT".to_string(),
            CanonicalType::Int16 => "SMALLINT".to_string(),
            CanonicalType::Int32 => "INT".to_string(),
            CanonicalType::Int64 => "BIGINT".to_string(),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: Some(scale),
            } => format!("DECIMAL({precision},{scale})"),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: None,
            } => format!("DECIMAL({precision})"),
            CanonicalType::Decimal { .. } => "DECIMAL".to_string(),
            CanonicalType::Float32 => "FLOAT".to_string(),
            CanonicalType::Float64 => "DOUBLE".to_string(),
            CanonicalType::Boolean => "BOOLEAN".to_string(),
            CanonicalType::Varchar(Some(length)) => format!("VARCHAR({length})"),
            CanonicalType::Varchar(None) => "VARCHAR(255)".to_string(),
            CanonicalType::Text => "TEXT".to_string(),
            CanonicalType::Blob => "BLOB".to_string(),
            CanonicalType::Date => "DATE".to_string(),
            CanonicalType::Time => "TIME(6)".to_string(),
            CanonicalType::TimestampUtc => "DATETIME(6)".to_string(),
            CanonicalType::Json => "JSON".to_string(),
            CanonicalType::Uuid => "CHAR(36)".to_string(),
            CanonicalType::Unknown(raw) => raw.clone(),
        },
        DbEngine::Sqlite => match data_type {
            CanonicalType::Int8
            | CanonicalType::Int16
            | CanonicalType::Int32
            | CanonicalType::Int64
            | CanonicalType::Boolean => "INTEGER".to_string(),
            CanonicalType::Decimal { .. } => "NUMERIC".to_string(),
            CanonicalType::Float32 | CanonicalType::Float64 => "REAL".to_string(),
            CanonicalType::Varchar(_)
            | CanonicalType::Text
            | CanonicalType::Date
            | CanonicalType::Time
            | CanonicalType::TimestampUtc
            | CanonicalType::Json
            | CanonicalType::Uuid
            | CanonicalType::Unknown(_) => "TEXT".to_string(),
            CanonicalType::Blob => "BLOB".to_string(),
        },
    }
}

fn render_literal(
    engine: DbEngine,
    data_type: &CanonicalType,
    value: &CanonicalValue,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    Ok(match value {
        CanonicalValue::Null => "NULL".to_string(),
        CanonicalValue::Bool(value) => match engine {
            DbEngine::Postgres => {
                if *value {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
            DbEngine::MySql | DbEngine::Sqlite => {
                if *value {
                    "1".to_string()
                } else {
                    "0".to_string()
                }
            }
        },
        CanonicalValue::Int(value) => value.to_string(),
        CanonicalValue::Decimal(value) => value.to_string(),
        CanonicalValue::FloatBits(bits) => render_float(engine, f64::from_bits(*bits), warnings),
        CanonicalValue::Text(text) => render_text(engine, data_type, text, warnings),
        CanonicalValue::Bytes(bytes) => render_bytes(engine, bytes),
        CanonicalValue::LargeBlob { byte_len, .. } => {
            return Err(DbError::SyncGen(format!(
                "no se puede generar un literal para un BLOB de {byte_len} bytes; omítelo antes"
            )))
        }
        CanonicalValue::TimestampMicros(micros) => {
            render_temporal(engine, data_type, *micros, warnings)
        }
    })
}

fn render_float(engine: DbEngine, value: f64, warnings: &mut Vec<String>) -> String {
    if value.is_nan() {
        return match engine {
            DbEngine::Postgres => "'NaN'::double precision".to_string(),
            DbEngine::MySql | DbEngine::Sqlite => {
                warnings.push(
                    "Un valor NaN no se puede representar en este motor; se usará NULL."
                        .to_string(),
                );
                "NULL".to_string()
            }
        };
    }
    if value.is_infinite() {
        return match engine {
            DbEngine::Postgres => {
                if value.is_sign_negative() {
                    "'-Infinity'::double precision".to_string()
                } else {
                    "'Infinity'::double precision".to_string()
                }
            }
            DbEngine::MySql | DbEngine::Sqlite => {
                warnings.push(
                    "Un valor infinito no se puede representar en este motor; se usará NULL."
                        .to_string(),
                );
                "NULL".to_string()
            }
        };
    }
    format!("{value:?}")
}

fn render_text(
    engine: DbEngine,
    data_type: &CanonicalType,
    text: &str,
    warnings: &mut Vec<String>,
) -> String {
    let escaped = escape_text(engine, text, warnings);
    match (engine, data_type) {
        (DbEngine::Postgres, CanonicalType::Json) => format!("'{escaped}'::jsonb"),
        (DbEngine::Postgres, CanonicalType::Uuid) => format!("'{escaped}'::uuid"),
        _ => format!("'{escaped}'"),
    }
}

fn escape_text(engine: DbEngine, text: &str, warnings: &mut Vec<String>) -> String {
    let text = if text.contains('\0') {
        warnings.push(
            "Se eliminó un byte NUL de un valor de texto: no se puede representar en SQL."
                .to_string(),
        );
        text.replace('\0', "")
    } else {
        text.to_string()
    };

    match engine {
        DbEngine::MySql => {
            let mut escaped = String::with_capacity(text.len());
            for character in text.chars() {
                match character {
                    '\'' => escaped.push_str("''"),
                    '\\' => escaped.push_str("\\\\"),
                    '\n' => escaped.push_str("\\n"),
                    '\r' => escaped.push_str("\\r"),
                    '\u{1a}' => escaped.push_str("\\Z"),
                    _ => escaped.push(character),
                }
            }
            escaped
        }
        DbEngine::Postgres | DbEngine::Sqlite => text.replace('\'', "''"),
    }
}

fn render_bytes(engine: DbEngine, bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    match engine {
        DbEngine::Postgres => format!("'\\x{hex}'::bytea"),
        DbEngine::MySql | DbEngine::Sqlite => format!("X'{hex}'"),
    }
}

fn render_temporal(
    engine: DbEngine,
    data_type: &CanonicalType,
    micros: i64,
    warnings: &mut Vec<String>,
) -> String {
    if matches!(data_type, CanonicalType::Time) {
        // MySQL admite TIME negativo y de hasta 838 horas; no se puede pasar
        // por `DateTime` sin perder el signo o la magnitud.
        return format!("'{}'", format_time_micros(micros));
    }

    let Some(instant) = DateTime::<Utc>::from_timestamp_micros(micros) else {
        warnings.push(format!(
            "El instante {micros} µs está fuera de rango; se usará NULL."
        ));
        return "NULL".to_string();
    };

    match data_type {
        CanonicalType::Date => format!("'{}'", instant.format("%Y-%m-%d")),
        _ => {
            let text = instant.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
            match engine {
                DbEngine::Postgres => format!("'{text}+00:00'"),
                DbEngine::MySql | DbEngine::Sqlite => format!("'{text}'"),
            }
        }
    }
}

fn format_time_micros(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let absolute = micros.unsigned_abs();
    let hours = absolute / 3_600_000_000;
    let minutes = (absolute / 60_000_000) % 60;
    let seconds = (absolute / 1_000_000) % 60;
    let fraction = absolute % 1_000_000;
    format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{fraction:06}")
}

fn format_key(pk: &[CanonicalValue]) -> String {
    pk.iter().map(display_value).collect::<Vec<_>>().join(", ")
}

fn display_value(value: &CanonicalValue) -> String {
    match value {
        CanonicalValue::Null => "NULL".to_string(),
        CanonicalValue::Bool(value) => value.to_string(),
        CanonicalValue::Int(value) => value.to_string(),
        CanonicalValue::Decimal(value) => value.to_string(),
        CanonicalValue::FloatBits(bits) => format!("{:?}", f64::from_bits(*bits)),
        CanonicalValue::Text(text) => {
            format!("\"{}\"", text.replace('\n', "\\n").replace('\r', "\\r"))
        }
        CanonicalValue::Bytes(bytes) => format!("<{} bytes>", bytes.len()),
        CanonicalValue::LargeBlob { byte_len, .. } => format!("<blob {byte_len} bytes>"),
        CanonicalValue::TimestampMicros(value) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::db::diff::data_diff::{hash_values, DataDiffOptions, DiffColumn, DiffMode};

    fn col(
        name: &str,
        ordinal: u32,
        data_type: CanonicalType,
        nullable: bool,
        primary_key_position: u32,
        default: Option<&str>,
    ) -> Column {
        Column {
            name: name.to_string(),
            ordinal,
            data_type,
            nullable,
            default: default.map(str::to_string),
            primary_key_position,
        }
    }

    fn table(
        name: &str,
        columns: Vec<Column>,
        indexes: Vec<Index>,
        constraints: Vec<Constraint>,
    ) -> Table {
        Table {
            name: name.to_string(),
            kind: TableKind::Table,
            columns,
            indexes: indexes
                .into_iter()
                .map(|index| (index.name.clone(), index))
                .collect(),
            constraints: constraints
                .into_iter()
                .map(|constraint| (constraint.name.clone(), constraint))
                .collect(),
            definition: None,
        }
    }

    fn schema(engine: DbEngine, schema_name: &str, tables: Vec<Table>) -> SchemaMeta {
        SchemaMeta {
            engine,
            schema: schema_name.to_string(),
            tables: tables
                .into_iter()
                .map(|table| (table.name.clone(), table))
                .collect(),
        }
    }

    fn empty_schema(engine: DbEngine, schema_name: &str) -> SchemaMeta {
        SchemaMeta {
            engine,
            schema: schema_name.to_string(),
            tables: BTreeMap::new(),
        }
    }

    fn users_schema(engine: DbEngine, schema_name: &str) -> SchemaMeta {
        schema(
            engine,
            schema_name,
            vec![table(
                "users",
                vec![
                    col("id", 1, CanonicalType::Int64, false, 1, None),
                    col(
                        "email",
                        2,
                        CanonicalType::Varchar(Some(255)),
                        false,
                        0,
                        None,
                    ),
                    col("active", 3, CanonicalType::Boolean, false, 0, Some("true")),
                    col("created", 4, CanonicalType::TimestampUtc, true, 0, None),
                ],
                vec![Index {
                    name: "ux_users_email".to_string(),
                    unique: true,
                    columns: vec!["email".to_string()],
                    partial: false,
                }],
                Vec::new(),
            )],
        )
    }

    fn users_plan() -> DataDiffPlan {
        DataDiffPlan {
            left_schema: "main".to_string(),
            right_schema: "main".to_string(),
            left_table: "users".to_string(),
            right_table: "users".to_string(),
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
                DiffColumn {
                    name: "active".to_string(),
                    left_type: CanonicalType::Boolean,
                    right_type: CanonicalType::Boolean,
                },
                DiffColumn {
                    name: "created".to_string(),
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
            mode: DiffMode::Merge,
            options: DataDiffOptions::default(),
        }
    }

    fn row(pk: Vec<CanonicalValue>, values: Vec<CanonicalValue>) -> StreamRow {
        let row_hash = hash_values(&values);
        StreamRow {
            pk: pk.into_boxed_slice(),
            values: values.into_boxed_slice(),
            row_hash,
        }
    }

    fn users_row(id: i128, name: &str, active: bool, created: i64) -> StreamRow {
        row(
            vec![CanonicalValue::Int(id)],
            vec![
                CanonicalValue::Int(id),
                CanonicalValue::Text(name.into()),
                CanonicalValue::Bool(active),
                CanonicalValue::TimestampMicros(created),
            ],
        )
    }

    fn ts() -> i64 {
        use chrono::TimeZone;
        chrono::Utc
            .with_ymd_and_hms(2024, 1, 2, 3, 4, 5)
            .single()
            .expect("fecha de prueba")
            .timestamp_micros()
            + 123_456
    }

    #[test]
    fn insert_agrupa_500_filas_por_lote() {
        let plan = users_plan();
        let diffs = (1..=500)
            .map(|id| RowDiff::LeftOnly(users_row(id, "n", true, ts())))
            .collect::<Vec<_>>();
        let script =
            generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
                .expect("script de 500 filas");

        assert_eq!(script.statements, 1);
        assert_eq!(script.sql.matches("INSERT INTO").count(), 1);
        assert_eq!(script.sql.matches(",\n    (").count(), 499);

        let diffs = (1..=501)
            .map(|id| RowDiff::LeftOnly(users_row(id, "n", true, ts())))
            .collect::<Vec<_>>();
        let script =
            generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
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

        let postgres =
            generate_dml_script(&plan, &diffs, DbEngine::Postgres, &SyncOptions::default())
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

        let script =
            generate_dml_script(&plan, &[diff], DbEngine::Postgres, &SyncOptions::default())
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
            .contains("-- OMITIDO: BLOB > 64KB en pk=1 (columna payload)"));
        assert!(script
            .sql
            .contains(r#"INSERT INTO "main"."files" ("id") VALUES"#));
        assert!(!script.sql.contains(r#""payload""#));
        assert!(!script.warnings.is_empty());
    }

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
                CanonicalValue::TimestampMicros((838 * 3600 + 59 * 60 + 59) * 1_000_000 + 999_999),
            ],
        );
        let script = generate_dml_script(
            &plan,
            &[RowDiff::LeftOnly(long)],
            DbEngine::MySql,
            &SyncOptions::default(),
        )
        .expect("TIME de 838 horas");
        assert!(script.sql.contains("'838:59:59.999999'"));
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
        assert!(script.sql.contains(r"'a\\b\nc''d'"));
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
        assert!(postgres.sql.contains(r"'\xdead'::bytea"));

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
        )
        .expect("NaN MySQL");
        assert!(mysql.sql.contains("NULL"));
        assert!(!mysql.warnings.is_empty());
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
            mode: DiffMode::Checksum,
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
}
