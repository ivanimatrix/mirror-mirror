//! Construcción del plan de comparación y selección de la clave de ordenamiento.

use std::collections::BTreeMap;

use crate::db::model::{CanonicalType, Column, Table, TableKind};
use crate::db::DbError;

use super::{DataDiffOptions, DataDiffPlan, DiffColumn, DiffMode, KeyColumn};

/// Construye el plan de comparación a partir de los metadatos de ambas tablas.
///
/// Proyecta la intersección de columnas, informa las columnas excluidas y
/// elige la clave de ordenamiento: `PRIMARY KEY`, después la primera clave
/// `UNIQUE` con columnas `NOT NULL` en ambos lados, luego la clave manual y,
/// si no hay ninguna, modo checksum.
pub fn build_plan(
    left_schema: &str,
    left_table: &Table,
    right_schema: &str,
    right_table: &Table,
    options: DataDiffOptions,
) -> Result<DataDiffPlan, DbError> {
    if left_table.kind != TableKind::Table || right_table.kind != TableKind::Table {
        return Err(DbError::DataDiff(
            "el data diff solo compara tablas, no vistas".into(),
        ));
    }

    let options = options.sanitized();
    let left_columns: BTreeMap<&str, &Column> = left_table
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();
    let right_columns: BTreeMap<&str, &Column> = right_table
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();

    let mut left_sorted: Vec<&Column> = left_table.columns.iter().collect();
    left_sorted.sort_by_key(|column| column.ordinal);

    let mut columns = Vec::new();
    let mut excluded_left = Vec::new();
    for left_column in left_sorted {
        match right_columns.get(left_column.name.as_str()) {
            Some(right_column) => columns.push(DiffColumn {
                name: left_column.name.clone(),
                left_type: left_column.data_type.clone(),
                right_type: right_column.data_type.clone(),
            }),
            None => excluded_left.push(left_column.name.clone()),
        }
    }

    let mut excluded_right = right_table
        .columns
        .iter()
        .filter(|column| !left_columns.contains_key(column.name.as_str()))
        .map(|column| column.name.clone())
        .collect::<Vec<_>>();
    excluded_left.sort();
    excluded_right.sort();

    if columns.is_empty() {
        return Err(DbError::DataDiff(format!(
            "las tablas '{}' y '{}' no comparten columnas",
            left_table.name, right_table.name
        )));
    }
    if columns.len() > usize::from(u16::MAX) {
        return Err(DbError::DataDiff(
            "la tabla tiene demasiadas columnas para el diff".into(),
        ));
    }

    // Prioridad de la especificación: PRIMARY KEY, después UNIQUE NOT NULL y,
    // por último, la clave elegida manualmente. Si ninguna es utilizable se
    // recurre al modo checksum.
    let key_names = match auto_key(left_table, right_table, &left_columns, &right_columns) {
        Some(candidate) => candidate,
        None => match options.key_columns.clone() {
            Some(key) if !key.is_empty() => key,
            _ => Vec::new(),
        },
    };

    let key = key_names
        .iter()
        .map(|name| {
            let left_column = left_columns.get(name.as_str()).ok_or_else(|| {
                DbError::DataDiff(format!(
                    "la columna de clave '{name}' no existe a la izquierda"
                ))
            })?;
            let right_column = right_columns.get(name.as_str()).ok_or_else(|| {
                DbError::DataDiff(format!(
                    "la columna de clave '{name}' no existe a la derecha"
                ))
            })?;
            validate_key_type(&left_column.data_type, name)?;
            validate_key_type(&right_column.data_type, name)?;
            let left_family = key_family(&left_column.data_type);
            let right_family = key_family(&right_column.data_type);
            if left_family != right_family {
                return Err(DbError::DataDiff(format!(
                    "la columna de clave '{name}' tiene tipos incompatibles entre los dos lados ({} vs {})",
                    left_column.data_type.canonical_name(),
                    right_column.data_type.canonical_name()
                )));
            }
            Ok(KeyColumn {
                name: name.clone(),
                left_type: left_column.data_type.clone(),
                right_type: right_column.data_type.clone(),
                nullable: left_column.nullable || right_column.nullable,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;

    let mode = if key.is_empty() {
        DiffMode::Checksum
    } else {
        DiffMode::Merge
    };

    Ok(DataDiffPlan {
        left_schema: left_schema.to_string(),
        right_schema: right_schema.to_string(),
        left_table: left_table.name.clone(),
        right_table: right_table.name.clone(),
        columns,
        key,
        excluded_left,
        excluded_right,
        mode,
        options,
    })
}

fn auto_key(
    left_table: &Table,
    right_table: &Table,
    left_columns: &BTreeMap<&str, &Column>,
    right_columns: &BTreeMap<&str, &Column>,
) -> Option<Vec<String>> {
    let mut candidates = Vec::new();
    for table in [left_table, right_table] {
        if let Some(primary) = primary_key_columns(table) {
            candidates.push(primary);
        }
        candidates.extend(unique_key_candidates(table));
    }

    candidates.into_iter().find(|candidate| {
        key_candidate_ok(
            candidate,
            left_table,
            right_table,
            left_columns,
            right_columns,
        )
    })
}

/// Comprueba que una candidata sirve para el merge-join en ambos lados:
/// existe en las dos tablas, no admite `NULL`, tiene un tipo comparable y es
/// realmente única a izquierda y derecha (si no, el merge detectaría duplicados
/// como [`DbError::SortOrderViolation`]).
fn key_candidate_ok(
    candidate: &[String],
    left_table: &Table,
    right_table: &Table,
    left_columns: &BTreeMap<&str, &Column>,
    right_columns: &BTreeMap<&str, &Column>,
) -> bool {
    !candidate.is_empty()
        && is_unique_on(left_table, candidate)
        && is_unique_on(right_table, candidate)
        && candidate.iter().all(|name| {
            let Some(left) = left_columns.get(name.as_str()) else {
                return false;
            };
            let Some(right) = right_columns.get(name.as_str()) else {
                return false;
            };
            !left.nullable
                && !right.nullable
                && validate_key_type(&left.data_type, name).is_ok()
                && validate_key_type(&right.data_type, name).is_ok()
                && key_family(&left.data_type) == key_family(&right.data_type)
        })
}

fn is_unique_on(table: &Table, candidate: &[String]) -> bool {
    primary_key_columns(table).is_some_and(|primary| same_column_set(&primary, candidate))
        || unique_key_candidates(table)
            .iter()
            .any(|unique| same_column_set(unique, candidate))
}

fn same_column_set(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().all(|name| right.contains(name))
}

fn primary_key_columns(table: &Table) -> Option<Vec<String>> {
    let mut columns = table
        .columns
        .iter()
        .filter(|column| column.is_primary_key())
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return None;
    }
    columns.sort_by_key(|column| column.primary_key_position);
    Some(
        columns
            .into_iter()
            .map(|column| column.name.clone())
            .collect(),
    )
}

fn unique_key_candidates(table: &Table) -> Vec<Vec<String>> {
    let mut candidates = table
        .indexes
        .values()
        .filter(|index| index.unique && !index.partial && !index.columns.is_empty())
        .filter(|index| {
            index.columns.iter().all(|name| {
                table
                    .columns
                    .iter()
                    .find(|column| column.name == *name)
                    .is_some_and(|column| !column.nullable)
            })
        })
        .map(|index| index.columns.clone())
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Familia de ordenación: dos tipos de la misma familia producen el mismo
/// orden en SQL y en [`CanonicalValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyFamily {
    Boolean,
    Integer,
    Decimal,
    Text,
    Temporal,
}

fn key_family(data_type: &CanonicalType) -> Option<KeyFamily> {
    match data_type {
        CanonicalType::Boolean => Some(KeyFamily::Boolean),
        CanonicalType::Int8
        | CanonicalType::Int16
        | CanonicalType::Int32
        | CanonicalType::Int64 => Some(KeyFamily::Integer),
        CanonicalType::Decimal { .. } => Some(KeyFamily::Decimal),
        CanonicalType::Varchar(_) | CanonicalType::Text | CanonicalType::Uuid => {
            Some(KeyFamily::Text)
        }
        CanonicalType::Date | CanonicalType::Time | CanonicalType::TimestampUtc => {
            Some(KeyFamily::Temporal)
        }
        CanonicalType::Float32
        | CanonicalType::Float64
        | CanonicalType::Blob
        | CanonicalType::Json
        | CanonicalType::Unknown(_) => None,
    }
}

fn validate_key_type(data_type: &CanonicalType, column: &str) -> Result<(), DbError> {
    if matches!(
        data_type,
        CanonicalType::Float32
            | CanonicalType::Float64
            | CanonicalType::Blob
            | CanonicalType::Json
            | CanonicalType::Unknown(_)
    ) {
        return Err(DbError::DataDiff(format!(
            "la columna de clave '{column}' tiene un tipo no soportado para el merge-join: {}",
            data_type.canonical_name()
        )));
    }
    Ok(())
}
