//! Generación de sentencias DML de sincronización.

use crate::db::diff::data_diff::{
    DataDiffPlan, DiffColumn, DiffMode, DiffSide, KeyColumn, RowDiff, StreamRow,
};
use crate::db::model::{CanonicalType, CanonicalValue, DbEngine};
use crate::db::DbError;

use super::{format_key, qualified, quote, render_literal, ScriptSink, SyncDirection, SyncOptions};

/// Generador incremental de DML que escribe en un [`ScriptSink`].
///
/// El consumidor puede alimentarlo lote a lote (por ejemplo, desde el almacén
/// temporal del data diff) y el texto se escribe directamente en el destino,
/// sin acumular todas las sentencias en memoria.
pub struct DmlScriptBuilder<'a> {
    plan: &'a DataDiffPlan,
    engine: DbEngine,
    direction: SyncDirection,
    batch_size: usize,
    pending_columns: Vec<String>,
    pending_rows: Vec<String>,
    sink: &'a mut dyn ScriptSink,
}

impl<'a> DmlScriptBuilder<'a> {
    pub fn new(
        plan: &'a DataDiffPlan,
        engine: DbEngine,
        options: &SyncOptions,
        sink: &'a mut dyn ScriptSink,
    ) -> Self {
        let options = options.clone().sanitized();
        Self {
            plan,
            engine,
            direction: options.direction,
            batch_size: options.insert_batch_size,
            pending_columns: Vec::new(),
            pending_rows: Vec::new(),
            sink,
        }
    }

    /// Escribe los comentarios iniciales sobre columnas excluidas.
    pub fn write_header(&mut self) -> Result<(), DbError> {
        if !self.plan.excluded_left.is_empty() {
            self.sink.comment(&format!(
                "-- Columnas excluidas (solo izquierda): {}",
                self.plan.excluded_left.join(", ")
            ))?;
        }
        if !self.plan.excluded_right.is_empty() {
            self.sink.comment(&format!(
                "-- Columnas excluidas (solo derecha): {}",
                self.plan.excluded_right.join(", ")
            ))?;
        }
        if !self.plan.excluded_blobs.is_empty() {
            self.sink.comment(&format!(
                "-- Columnas BLOB excluidas por configuración: {}",
                self.plan.excluded_blobs.join(", ")
            ))?;
            self.sink.warn(format!(
                "Las columnas BLOB {} no se compararon ni se sincronizarán (modo excluir).",
                self.plan.excluded_blobs.join(", ")
            ));
        }
        Ok(())
    }

    /// Añade una diferencia de fila.
    pub fn push(&mut self, diff: &RowDiff) -> Result<(), DbError> {
        if self.plan.mode != DiffMode::Merge {
            return Err(DbError::SyncGen(
                "no se puede generar DML por fila sin una clave única; usa solo DDL".to_string(),
            ));
        }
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

    /// Vacía los `INSERT` pendientes. Debe llamarse al terminar.
    pub fn finish(mut self) -> Result<(), DbError> {
        self.flush_inserts()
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
            if matches!(
                value,
                CanonicalValue::LargeBlob { .. } | CanonicalValue::LargeBlobSize { .. }
            ) {
                omitted.push(column.name.clone());
                continue;
            }
            let data_type = side_type(column, source_side);
            let literal = render_literal(self.engine, data_type, value, self.sink.warnings_mut())?;
            columns.push(quote(self.engine, &column.name));
            literals.push(literal);
        }

        if !omitted.is_empty() {
            let key = format_key(&row.pk);
            for column in &omitted {
                self.sink.comment(&format!(
                    "-- OMITIDO: BLOB no transferible en pk={key} (columna {column})"
                ))?;
            }
            self.sink.warn(format!(
                "Se omitieron columnas BLOB grandes en la fila con pk={key}; revisa el script."
            ));
        }

        if columns.is_empty() {
            self.sink.comment(&format!(
                "-- OMITIDO: fila sin columnas insertables en pk={}",
                format_key(&row.pk)
            ))?;
            return Ok(());
        }

        if columns != self.pending_columns {
            self.flush_inserts()?;
            self.pending_columns = columns;
        }
        self.pending_rows.push(format!("({})", literals.join(", ")));
        if self.pending_rows.len() >= self.batch_size {
            self.flush_inserts()?;
        }
        Ok(())
    }

    fn push_delete(&mut self, row: &StreamRow, target_side: DiffSide) -> Result<(), DbError> {
        self.flush_inserts()?;
        let plan = self.plan;
        let target = self.target_table();
        let predicate = where_clause(
            self.engine,
            &plan.key,
            &row.pk,
            target_side,
            self.sink.warnings_mut(),
        )?;
        self.sink
            .statement(&format!("DELETE FROM {target} WHERE {predicate};"))
    }

    fn push_update(
        &mut self,
        pk: &[CanonicalValue],
        source_row: &StreamRow,
        diff_cols: &[u16],
        source_side: DiffSide,
        target_side: DiffSide,
    ) -> Result<(), DbError> {
        self.flush_inserts()?;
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
            if matches!(
                value,
                CanonicalValue::LargeBlob { .. } | CanonicalValue::LargeBlobSize { .. }
            ) {
                self.sink.comment(&format!(
                    "-- OMITIDO: BLOB no transferible en pk={} (columna {})",
                    format_key(pk),
                    column.name
                ))?;
                self.sink.warn(format!(
                    "Se omitió la actualización de la columna BLOB grande '{}'.",
                    column.name
                ));
                continue;
            }
            let data_type = side_type(column, source_side);
            let literal = render_literal(self.engine, data_type, value, self.sink.warnings_mut())?;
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
            self.sink.warnings_mut(),
        )?;
        self.sink.statement(&format!(
            "UPDATE {target} SET {} WHERE {predicate};",
            assignments.join(", ")
        ))
    }

    fn flush_inserts(&mut self) -> Result<(), DbError> {
        if self.pending_rows.is_empty() {
            return Ok(());
        }
        let target = self.target_table();
        let columns = self.pending_columns.join(", ");
        let values = self.pending_rows.join(",\n    ");
        self.pending_rows.clear();
        self.sink.statement(&format!(
            "INSERT INTO {target} ({columns}) VALUES\n    {values};"
        ))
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
        if matches!(
            value,
            CanonicalValue::LargeBlob { .. } | CanonicalValue::LargeBlobSize { .. }
        ) {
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
