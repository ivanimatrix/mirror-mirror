//! Generación de sentencias DML de sincronización.

use crate::db::diff::data_diff::{
    DataDiffPlan, DiffColumn, DiffSide, KeyColumn, RowDiff, StreamRow,
};
use crate::db::model::{CanonicalType, CanonicalValue, DbEngine};
use crate::db::DbError;

use super::{
    finish_script, format_key, qualified, quote, render_literal, Body, SyncDirection, SyncOptions,
    SyncScript,
};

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

    pub(super) fn finish_body(mut self) -> Result<Body, DbError> {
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
